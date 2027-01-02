use crate::harness::{
    CallbackSpec, DEFAULT_SAMPLE_RATE, EventLog, build_client_with, init_test_tracing, observe,
    shared_relay_map,
};
use iroh::SecretKey;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CodecConfig, Statistics};
use tokio::time::{sleep, timeout};

async fn wait_for_sample(
    samples: &EventLog<Statistics>,
    what: &str,
    expected: impl Fn(&Statistics) -> bool,
) -> Statistics {
    let found = timeout(Duration::from_secs(20), async {
        loop {
            if let Some(sample) = samples.snapshot().last().filter(|last| expected(last)) {
                return sample.clone();
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    found.unwrap_or_else(|_| panic!("{what}: {:?}", samples.snapshot().last()))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_room_reports_the_connection_of_each_member_and_keeps_the_traffic_of_who_left() {
    init_test_tracing();
    let keys = [(); 3].map(|()| SecretKey::generate());
    let members = keys.each_ref().map(|key| key.public().to_string());
    let samples = EventLog::<Statistics>::default();
    let mut clients = Vec::new();
    for (index, key) in keys.into_iter().enumerate() {
        let samples = samples.clone();
        let client = build_client_with(
            shared_relay_map(),
            key,
            vec![],
            &CodecConfig::new(true, true, 5.0),
            MockAudioHost::new(
                MockAudioInput::default(),
                DEFAULT_SAMPLE_RATE,
                MockAudioOutput,
                DEFAULT_SAMPLE_RATE,
            ),
            Arc::new(Mutex::new(Vec::new())),
            CallbackSpec {
                statistics: (index == 0).then(|| {
                    observe(move |sample| {
                        samples.record(sample);
                        Box::pin(async {})
                    })
                }),
                ..Default::default()
            },
        )
        .await;
        client.telepathy.join_room(members.to_vec()).await.unwrap();
        clients.push(client);
    }

    let full = wait_for_sample(&samples, "both members are measured", |sample| {
        sample.members.len() == 2
            && sample.members.iter().all(|member| {
                member.latency.is_some()
                    && member.upload_bandwidth > 0
                    && member.download_bandwidth > 0
            })
    })
    .await;
    let mut reported: Vec<_> = full.members.iter().map(|member| &member.peer_id).collect();
    reported.sort();
    let mut others: Vec<_> = members[1..].iter().collect();
    others.sort();
    assert_eq!(reported, others);
    assert_eq!(
        Some(full.latency),
        full.members
            .iter()
            .filter_map(|member| member.latency)
            .max()
    );
    let sum = |of: fn(&telepathy_core::types::MemberStatistics) -> usize| {
        full.members.iter().map(of).sum::<usize>()
    };
    assert_eq!(full.upload_bandwidth, sum(|member| member.upload_bandwidth));
    assert_eq!(
        full.download_bandwidth,
        sum(|member| member.download_bandwidth)
    );

    clients.pop().unwrap().telepathy.shutdown().await;
    let after = wait_for_sample(&samples, "the member is gone", |sample| {
        sample.members.len() == 1
    })
    .await;
    assert_eq!(after.members[0].peer_id, members[1]);
    assert!(after.upload_bandwidth >= full.upload_bandwidth);
    assert!(after.download_bandwidth >= full.download_bandwidth);

    for client in clients {
        client.telepathy.shutdown().await;
    }
}
