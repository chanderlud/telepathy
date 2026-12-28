//! Whole shares between two coordinators. Scripts stand in for FFmpeg and ffplay, because no
//! capture device of this platform is supported.

use super::*;
use crate::internal::call::slot::CallId;
use crate::internal::callbacks::{EventAnswer, EventHandler};
use crate::internal::directory::DirectoryHandle;
use crate::internal::messages::AudioHeader;
use crate::internal::session::ControlReader;
use crate::internal::video::MAX_WAITING_EVENTS;
use crate::internal::{ALPN, TelepathyHandle};
use crate::overlay::Overlay;
use crate::types::{
    CodecConfig, Contact, CoreEvent, NetworkConfig, VideoCapabilityAvailability, VideoMediaFormat,
    VideoRole,
};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

const PROGRAMS: &str = "TELEPATHY_TEST_VIDEO_PROGRAMS";

/// Sends its own arguments over and over, so that a player shows whose screen it received.
/// Its decoder for NVIDIA cards does not work on this machine.
const FFMPEG: &str = r#"#!/bin/sh
case "$*" in
    *-encoders*) echo ' V....D libx264 H.264'; exit;;
    *"-c:v h264_cuvid "*) exit 1;;
    *"-framerate 7 "*) exit 1;;
    *"-frames:v 1 "*) exit;;
esac
: > "$(dirname "$0")/capture.$$"
while echo "$*"; do sleep 0.01; done
"#;

/// Stores what it is given until the file `close` exists.
const FFPLAY: &str = r#"#!/bin/sh
case "$*" in
    *-decoders*) echo ' V....D h264 H.264'; echo ' V....D h264_cuvid H.264'; exit;;
    *"-vcodec h264_cuvid "*) exit 1;;
esac
directory=$(dirname "$0")
: > "$directory/player.$$"
while read -r line; do
    [ -e "$directory/close" ] && exit
    echo "$line" >> "$directory/played.$$"
done
"#;

/// The scripts and what they wrote.
struct Programs(PathBuf);

impl Programs {
    fn files(&self, prefix: &str) -> Vec<PathBuf> {
        std::fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                let name = path.file_name().unwrap().to_string_lossy();
                name.starts_with(prefix)
            })
            .collect()
    }

    /// The process IDs of the scripts that ran. They are in the names of the files, because a
    /// script can be killed before it has written anything.
    fn started(&self, prefix: &str) -> Vec<String> {
        self.files(prefix)
            .iter()
            .map(|path| path.extension().unwrap().to_str().unwrap().to_string())
            .collect()
    }

    fn running(&self, prefix: &str) -> Vec<String> {
        let mut processes = self.started(prefix);
        processes.retain(|process| Path::new("/proc").join(process).exists());
        processes
    }

    /// Waits until a player has received something of the share with `bitrate`.
    async fn played(&self, bitrate: u32) {
        let argument = format!("-b:v {bitrate} ");
        timeout(Duration::from_secs(10), async {
            while !self.files("played.").iter().any(|path| {
                std::fs::read_to_string(path).is_ok_and(|played| played.contains(&argument))
            }) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the player receives the share");
    }
}

/// What this process logs at the level of a release build.
#[derive(Clone, Default)]
struct ReleaseLog(Arc<Mutex<Vec<u8>>>);

impl ReleaseLog {
    fn capture() -> Self {
        let log = Self::default();
        let writer = log.clone();
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::WARN)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .init();
        log
    }

    fn records(&self) -> Vec<String> {
        let log = String::from_utf8(self.0.lock().unwrap().clone()).unwrap();
        log.lines().map(str::to_string).collect()
    }
}

impl std::io::Write for ReleaseLog {
    fn write(&mut self, record: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(record);
        Ok(record.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// One peer of a direct call, whose task does what the call controller does for video.
struct Peer {
    commands: Sender<VideoCommand>,
    lifecycle: UnboundedReceiver<VideoLifecycleEvent>,
    end_call: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl Peer {
    fn new(connection: Connection) -> Self {
        let (commands, receiver) = channel(CALL_VIDEO_CAPACITY);
        let (events, lifecycle) = unbounded_channel();
        let (end_call, mut ended) = oneshot::channel();
        let task = tokio::spawn(async move {
            let peer = connection.remote_id();
            let sessions = Arc::new(VideoSessions::new(peer.to_string(), events));
            let config = ScreenshareConfig::default();
            let mut send =
                ControlWriter::new(connection.clone(), connection.open_uni().await.unwrap());
            // The other side sees the control stream once something is written to it.
            let ignored = VideoControl::ready(VideoSessionId::new());
            send.enqueue(&ProtocolMessage::video(ignored)).unwrap();
            let controls = connection.accept_uni().await.unwrap();
            let mut controls = FramedRead::new(controls, control_codec());
            let mut video = CallVideo::new(&sessions, &config, &connection, receiver);
            loop {
                select! {
                    biased;
                    _ = &mut ended => break,
                    action = video.next_action() => {
                        if video.apply(action, peer, &mut send).await.is_err() {
                            break;
                        }
                    }
                    message = read_message(&mut controls) => {
                        let Ok(ProtocolMessage::Video { envelope }) = message else {
                            break;
                        };
                        if let Some(reply) = video.receive(&envelope).await {
                            _ = send.enqueue(&ProtocolMessage::video(reply));
                        }
                    }
                }
            }
            video.close_commands();
            video.shut_down().await;
        });
        Self {
            commands,
            lifecycle,
            end_call,
            task,
        }
    }

    async fn share(&self, bitrate: u32) -> VideoSessionId {
        let config = RecordingConfig {
            bitrate,
            ..recording()
        };
        let prepared = async { Ok((config, display(1280, 720))) };
        match prepare_video_start(self.commands.clone(), prepared).await {
            VideoStartOutcome::Requested(identity) => identity.session_id,
            other => panic!("the share does not start: {other:?}"),
        }
    }

    async fn stop(&self, session_id: VideoSessionId) -> VideoStopOutcome {
        let (result, outcome) = oneshot::channel();
        let stop = VideoCommand::Stop { session_id, result };
        self.commands.send(stop).await.unwrap();
        timeout(Duration::from_secs(5), outcome)
            .await
            .expect("the stop is answered")
            .unwrap()
    }

    /// Takes events up to the one that brings `session_id` to `phase`.
    async fn reaches(
        &mut self,
        session_id: VideoSessionId,
        phase: VideoPhase,
    ) -> VideoLifecycleEvent {
        timeout(Duration::from_secs(15), async {
            loop {
                let event = self.lifecycle.recv().await.unwrap();
                if event.identity.session_id != session_id {
                    continue;
                }
                if event.phase == phase {
                    return event;
                }
                assert_ne!(event.phase, VideoPhase::Terminal, "{event:?}");
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the session reaches {phase:?}"))
    }

    async fn ends(&mut self, session_id: VideoSessionId) -> Option<VideoTerminalReason> {
        self.reaches(session_id, VideoPhase::Terminal)
            .await
            .terminal_reason
    }

    /// Ends the call and returns the events nobody has taken.
    async fn hang_up(mut self) -> Vec<VideoLifecycleEvent> {
        _ = self.end_call.send(());
        timeout(Duration::from_secs(5), self.task)
            .await
            .expect("the call ends")
            .unwrap();
        std::iter::from_fn(|| self.lifecycle.try_recv().ok()).collect()
    }
}

struct Call {
    endpoints: [iroh::Endpoint; 2],
    connection: Connection,
    alice: Peer,
    bob: Peer,
}

impl Call {
    async fn connect() -> Self {
        let (client, server, outbound, inbound) = iroh_pair().await;
        Self {
            endpoints: [client, server],
            connection: outbound.clone(),
            alice: Peer::new(outbound),
            bob: Peer::new(inbound),
        }
    }

    async fn end(self) -> [Vec<VideoLifecycleEvent>; 2] {
        let left = [self.alice.hang_up().await, self.bob.hang_up().await];
        for endpoint in self.endpoints {
            endpoint.close().await;
        }
        left
    }
}

/// A caller that moves its accepted call from one session to the next, over the wire.
struct MovingCaller {
    endpoints: [iroh::Endpoint; 2],
    handle: TelepathyHandle<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    directory: DirectoryHandle,
    /// The callee answers no video event until this gets permits.
    awake: Arc<Semaphore>,
    told: Arc<Mutex<Vec<VideoLifecycleEvent>>>,
    replaced: Vec<(Connection, ControlWriter, ControlReader)>,
}

impl MovingCaller {
    async fn new() -> Self {
        let (client, server) = loop {
            let (client, server, ..) = iroh_pair().await;
            // A new connection of the peer that sorts first replaces its session.
            if client.id() < server.id() {
                break (client, server);
            }
        };
        let awake = Arc::new(Semaphore::new(0));
        let told = Arc::new(Mutex::new(Vec::new()));
        let (prompts, mut opened) = unbounded_channel();
        let on_event: EventHandler = {
            let (awake, told) = (Arc::clone(&awake), Arc::clone(&told));
            Arc::new(move |event| match event {
                CoreEvent::IncomingCall(call) => {
                    prompts.send(CallId(call.prompt_id)).unwrap();
                    Box::pin(async { Ok(()) })
                }
                CoreEvent::Video(event) => {
                    told.lock().unwrap().push(event);
                    let awake = Arc::clone(&awake);
                    Box::pin(async move {
                        awake.acquire().await?.forget();
                        Ok(())
                    })
                }
                _ => Box::pin(async { Ok(()) }) as EventAnswer,
            })
        };
        let handle = TelepathyHandle::new(
            MockAudioHost::default(),
            &NetworkConfig::default(),
            &ScreenshareConfig::default(),
            &Overlay::default(),
            &CodecConfig::default(),
            on_event,
        );
        let contact = Contact::new("Søren Ødegård".into(), client.id().to_string()).unwrap();
        handle
            .set_identity(&server.secret_key().to_bytes(), vec![contact], vec![])
            .await
            .unwrap();
        let slot = handle.call_slot.clone();
        tokio::spawn(async move {
            while let Some(call) = opened.recv().await {
                slot.answer(call, true);
            }
        });
        let (directory, task) =
            DirectoryHandle::new(handle.call_slot.clone(), Arc::clone(&handle.audio));
        tokio::spawn(task.run());
        handle.directories.install(&directory, server.id());
        Self {
            endpoints: [client, server],
            handle,
            directory,
            awake,
            told,
            replaced: Vec::new(),
        }
    }

    /// Opens a session that replaces the one before and sends the offer of the call on it.
    /// Returns whether the callee is in the call there.
    async fn move_call(&mut self) -> bool {
        let [client, server] = &self.endpoints;
        let (connection, inbound) = tokio::join!(
            async { client.connect(server.addr(), ALPN).await.unwrap() },
            async { server.accept().await.unwrap().await.unwrap() },
        );
        let (sessions, directory) = (self.handle.sessions.clone(), self.directory.clone());
        let peer = client.id();
        tokio::spawn(async move {
            let scope = CancellationToken::new();
            sessions
                .initialize_session(peer, inbound, None, None, None, &scope, &scope, &directory)
                .await
        });
        let (send, recv) = connection.open_bi().await.unwrap();
        let writer = ControlWriter::new(connection.clone(), send);
        self.replaced
            .push((connection, writer, ControlReader::new(recv)));
        self.send(ProtocolMessage::Hello {
            ringtone: None,
            audio_header: AudioHeader {
                sample_rate: 48_000,
                codec_enabled: true,
                vbr: true,
                residual_bits: 5.0,
            },
            room_hash: None,
            offer_id: 0x5ea5_0000_0000_0001,
        });
        self.receives(|message| match message {
            ProtocolMessage::HelloAck { .. } => Some(true),
            ProtocolMessage::Reject { .. } | ProtocolMessage::Busy { .. } => Some(false),
            _ => None,
        })
        .await
    }

    fn send(&mut self, message: ProtocolMessage) {
        let (_, writer, _) = self.replaced.last_mut().unwrap();
        writer.enqueue(&message).unwrap();
    }

    async fn receives<T>(&mut self, mut matches: impl FnMut(ProtocolMessage) -> Option<T>) -> T {
        let (_, _, reader) = self.replaced.last_mut().unwrap();
        timeout(Duration::from_secs(10), async {
            loop {
                if let Some(found) = matches(reader.next().await.expect("the session stays open")) {
                    return found;
                }
            }
        })
        .await
        .expect("the callee answers")
    }

    /// Waits until the frontend was told that `share` started and then ended.
    async fn hears_the_end_of(&self, share: VideoSessionId) {
        let phases = || {
            let told = self.told.lock().unwrap();
            let events = told
                .iter()
                .filter(|event| event.identity.session_id == share);
            events.map(|event| event.phase).collect::<Vec<_>>()
        };
        timeout(Duration::from_secs(10), async {
            while phases().last() != Some(&VideoPhase::Terminal) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the frontend hears the end of every share");
        assert_eq!(phases(), [VideoPhase::Starting, VideoPhase::Terminal]);
    }

    /// Returns the ID of the offered share if the callee took it.
    async fn offer(&mut self) -> Option<VideoSessionId> {
        let session_id = VideoSessionId::new();
        self.send(ProtocolMessage::video(VideoControl::offer(
            session_id,
            display(1280, 720),
        )));
        let taken = self
            .receives(|message| {
                let ProtocolMessage::Video { envelope } = message else {
                    return None;
                };
                let control = envelope.open().unwrap();
                (control.session_id() == session_id).then(|| match control.message() {
                    VideoMessage::Ready => true,
                    VideoMessage::Reject(VideoRejectReason::SessionUnavailable) => false,
                    other => panic!("the callee answers {other:?}"),
                })
            })
            .await;
        taken.then_some(session_id)
    }
}

/// Runs `share` in a second process of the test `name`, which finds the scripts first in its
/// `PATH`. Other tests use the real programs, and a process has only one `PATH`.
fn with_programs(name: &str, share: impl AsyncFnOnce(Programs)) {
    if let Some(directory) = std::env::var_os(PROGRAMS) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        return runtime.block_on(share(Programs(directory.into())));
    }
    use std::os::unix::fs::PermissionsExt;
    let directory = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir(&directory).unwrap();
    for (program, script) in [("ffmpeg", FFMPEG), ("ffplay", FFPLAY)] {
        let path = directory.join(program);
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
    }
    let module = module_path!().split_once("::").unwrap().1;
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::{name}"), "--exact", "--nocapture"])
        .env(PROGRAMS, &directory)
        .env(
            "PATH",
            format!("{}:{}", directory.display(), std::env::var("PATH").unwrap()),
        )
        .output()
        .unwrap();
    std::fs::remove_dir_all(&directory).unwrap();
    let printed = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && printed.contains("1 passed"),
        "{printed}{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn both_peers_share_at_once_and_one_share_outlives_the_other() {
    with_programs(
        "both_peers_share_at_once_and_one_share_outlives_the_other",
        async |programs| {
            let mut call = Call::connect().await;
            let (from_alice, from_bob) =
                tokio::join!(call.alice.share(1_000_001), call.bob.share(2_000_002));
            for peer in [&mut call.alice, &mut call.bob] {
                let mut active = Vec::new();
                while active.len() < 2 {
                    let event = timeout(Duration::from_secs(15), peer.lifecycle.recv())
                        .await
                        .expect("both shares become active")
                        .unwrap();
                    assert_ne!(event.phase, VideoPhase::Terminal, "{event:?}");
                    if event.phase == VideoPhase::Active {
                        active.push((event.identity.session_id, event.role));
                    }
                }
                active.sort_by_key(|(_, role)| *role == VideoRole::Receiver);
                assert_eq!(active[0].1, VideoRole::Sender);
                assert_eq!(active[1].1, VideoRole::Receiver);
                assert_ne!(active[0].0, active[1].0);
            }
            programs.played(1_000_001).await;
            programs.played(2_000_002).await;

            assert_eq!(call.alice.stop(from_alice).await, VideoStopOutcome::Stopped);

            let stopped = Some(VideoTerminalReason::Stopped);
            assert_eq!(call.alice.ends(from_alice).await, stopped);
            assert_eq!(call.bob.ends(from_alice).await, stopped);
            assert_eq!(programs.running("capture.").len(), 1);
            assert_eq!(programs.running("player.").len(), 1);
            let [alice, bob] = call.end().await;
            for (events, role) in [(alice, VideoRole::Receiver), (bob, VideoRole::Sender)] {
                let ended: Vec<_> = events
                    .iter()
                    .map(|event| (event.identity.session_id, event.role, event.phase))
                    .collect();
                assert_eq!(ended, [(from_bob, role, VideoPhase::Terminal)]);
            }
            assert_eq!(programs.running("capture."), [""; 0]);
            assert_eq!(programs.running("player."), [""; 0]);
        },
    );
}

#[test]
fn a_share_that_starts_again_and_again_leaves_no_process() {
    with_programs(
        "a_share_that_starts_again_and_again_leaves_no_process",
        async |programs| {
            let mut call = Call::connect().await;
            for round in 0..12 {
                let session_id = call.alice.share(1_000_000 + round).await;
                // Every other share is stopped while it starts.
                if round % 2 == 0 {
                    call.alice.reaches(session_id, VideoPhase::Active).await;
                    call.bob.reaches(session_id, VideoPhase::Active).await;
                }
                assert_eq!(call.alice.stop(session_id).await, VideoStopOutcome::Stopped);
                assert_eq!(
                    call.alice.stop(session_id).await,
                    VideoStopOutcome::NotFound
                );
                assert_eq!(
                    call.alice.ends(session_id).await,
                    Some(VideoTerminalReason::Stopped)
                );
                assert_eq!(programs.running("capture."), [""; 0]);
            }
            assert!(programs.started("capture.").len() >= 6);
            let [alice, _] = call.end().await;
            assert!(alice.is_empty(), "{alice:?}");
            assert_eq!(programs.running("player."), [""; 0]);
        },
    );
}

#[test]
fn a_capture_that_is_killed_fails_the_share_for_both_peers() {
    with_programs(
        "a_capture_that_is_killed_fails_the_share_for_both_peers",
        async |programs| {
            let log = ReleaseLog::capture();
            let mut call = Call::connect().await;
            let session_id = call.bob.share(3_000_000).await;
            programs.played(3_000_000).await;

            let capture = programs.running("capture.").pop().unwrap();
            let kill = std::process::Command::new("kill")
                .args(["-9", &capture])
                .status();
            assert!(kill.unwrap().success());

            let failed = Some(VideoTerminalReason::Failed);
            assert_eq!(call.bob.ends(session_id).await, failed);
            assert_eq!(call.alice.ends(session_id).await, failed);
            let records = log.records();
            let [record] = records.as_slice() else {
                panic!("only the sharing user's FFmpeg failed: {records:?}");
            };
            assert!(record.contains("signal: 9"), "{record}");
            assert_eq!(programs.running("player."), [""; 0]);
            let next = call.bob.share(3_500_000).await;
            call.alice.reaches(next, VideoPhase::Active).await;
            call.end().await;
        },
    );
}

#[test]
fn closing_the_player_window_stops_the_share_for_both_peers() {
    with_programs(
        "closing_the_player_window_stops_the_share_for_both_peers",
        async |programs| {
            let mut call = Call::connect().await;
            let session_id = call.alice.share(4_000_000).await;
            programs.played(4_000_000).await;

            std::fs::write(programs.0.join("close"), "").unwrap();

            let stopped = Some(VideoTerminalReason::Stopped);
            assert_eq!(call.bob.ends(session_id).await, stopped);
            assert_eq!(call.alice.ends(session_id).await, stopped);
            assert_eq!(programs.running("capture."), [""; 0]);
            call.end().await;
        },
    );
}

#[test]
fn settings_that_ffmpeg_rejects_leave_the_ones_before_in_place() {
    with_programs(
        "settings_that_ffmpeg_rejects_leave_the_ones_before_in_place",
        async |_| {
            let config = ScreenshareConfig::default();
            let update = |framerate| {
                config.update_recording_config(
                    "libx264".into(),
                    "GDI Grab".into(),
                    3_000_000,
                    framerate,
                    None,
                )
            };

            update(30).await.unwrap();
            assert!(update(7).await.is_err());

            let saved = config.recording_config().await.unwrap();
            assert_eq!(saved.framerate(), 30);
            assert_eq!(saved.bitrate(), 3_000_000);
            assert_eq!(config.capabilities().await.encoders(), ["libx264"]);
            let capabilities = config.video_capabilities().await;
            assert_eq!(capabilities.send, VideoCapabilityAvailability::Available);
            assert_eq!(
                capabilities.receive_formats,
                [VideoMediaFormat::MpegTs(VideoCodec::H264)]
            );
        },
    );
}

/// The replacement can start sharing while the processes of the old session still exit.
#[test]
fn a_session_replaced_during_a_share_ends_it_and_the_next_one_can_share() {
    with_programs(
        "a_session_replaced_during_a_share_ends_it_and_the_next_one_can_share",
        async |programs| {
            let mut old = Call::connect().await;
            let lost = old.alice.share(5_000_000).await;
            programs.played(5_000_000).await;
            let mut new = Call::connect().await;

            old.connection.close(0u32.into(), b"replaced");
            let shared = new.alice.share(6_000_000).await;

            new.alice.reaches(shared, VideoPhase::Active).await;
            programs.played(6_000_000).await;
            for peer in [&mut old.alice, &mut old.bob] {
                let reason = peer.ends(lost).await;
                assert!(
                    matches!(
                        reason,
                        Some(VideoTerminalReason::Teardown | VideoTerminalReason::TransportEnded)
                    ),
                    "{reason:?}"
                );
            }
            assert_eq!(programs.running("capture.").len(), 1);
            assert_eq!(programs.running("player.").len(), 1);
            old.end().await;
            new.end().await;
            assert_eq!(programs.running("capture."), [""; 0]);
            assert_eq!(programs.running("player."), [""; 0]);
        },
    );
}

/// Every session starts with no shares, and the frontend has not answered the events of the
/// ones before.
#[test]
fn the_sessions_a_call_moves_through_share_one_limit_of_waiting_events() {
    with_programs(
        "the_sessions_a_call_moves_through_share_one_limit_of_waiting_events",
        async |_| {
            let mut caller = MovingCaller::new().await;
            let mut shares = Vec::new();
            for session in 0..8 {
                assert!(caller.move_call().await, "session {session} takes the call");
                while let Some(share) = caller.offer().await {
                    let stop = VideoControl::stop(share, VideoTerminalReason::Stopped);
                    caller.send(ProtocolMessage::video(stop));
                    shares.push(share);
                }
            }

            caller.awake.add_permits(Semaphore::MAX_PERMITS);
            for share in &shares {
                caller.hears_the_end_of(*share).await;
            }
            assert_eq!(
                caller.told.lock().unwrap().len(),
                MAX_WAITING_EVENTS,
                "events waited for the frontend"
            );

            // Awake, it gets shares again. One that still runs ends with its session.
            let running = caller.offer().await.expect("the callee takes the share");
            assert!(caller.move_call().await);
            caller.hears_the_end_of(running).await;
        },
    );
}
