//! What the core integration tests share.

mod audio_hosts;
mod call_states;
mod client;
mod logs;
mod network;
mod recording_frontend;
mod room_events;
mod scripted_peer;
mod sessions;
mod signals;

pub(crate) use audio_hosts::{
    CallbackCapturingAudioHost, DEFAULT_SAMPLE_RATE, DeviceSelectionOperation,
    DeviceSelectionProbe, InputSampleRateGate, MOCK_DEVICE_ID, OutputOpenGate, RecordingOutput,
    STALE_INPUT_DEVICE_ID, STALE_OUTPUT_DEVICE_ID, SequencedInput, StreamErrorProbe,
    simulated_device_changed, simulated_realtime_denied, simulated_stream_error, simulated_xrun,
    stream_error_scenario,
};
pub(crate) use call_states::{
    assert_call_slot_idle, assert_no_busy_end, assert_no_call_ended_before_connected,
    assert_no_call_ended_contains, assert_slot_remains_outside_direct_call_states,
    call_state_snapshot, wait_for_active_transport, wait_for_call_ended_contains,
    wait_for_connected, wait_for_slot_idle, wait_for_slot_room_call,
};
pub(crate) use client::{
    ClientHarness, MANAGER_BOUND, RecordingTelepathyHandle, TwoClientShutdownGuard, build_client,
    build_client_on, build_client_with, build_client_with_accept_probe, start_ready_manager,
    started_handle, unstarted_handle,
};
pub(crate) use logs::{
    init_test_tracing, log_lines_containing, wait_for_log_line, wait_for_log_line_count,
};
pub(crate) use network::{
    in_process_network_config, loopback, relay_only_network_config, shared_address_lookup,
    shared_relay_map,
};
pub(crate) use recording_frontend::{
    CallbackSpec, ManagerLifecycle, Observe, Observed, PendingAcceptProbe, PromptAnswers,
    RecordingEvents, SessionStatusProbe, observe,
};
pub(crate) use room_events::{
    RoomEventKind, assert_room_event_sequence, assert_room_rejoin_sequence, room_join_count,
    room_leave_count, sorted_room_members, wait_for_no_extra_room_leave, wait_for_room_join_count,
    wait_for_room_leave_count,
};
pub(crate) use scripted_peer::{
    SESSION_ALPN, ScriptedAttachment, ScriptedControl, ScriptedFrame, ScriptedPeer, ScriptedRecv,
    ScriptedRejectReason, ScriptedSend, accept_scripted_stream, bind_scripted_peer,
    bind_scripted_peer_with_alpn, open_scripted_session, open_scripted_session_with,
    open_scripted_session_with_window, open_scripted_stream, read_scripted_control,
    read_scripted_control_within, send_scripted_control, write_without_pause,
};
pub(crate) use sessions::{
    wait_for_initial_sessions, wait_for_sessions, wait_for_stable_session_pair,
};
pub(crate) use signals::{EventLog, Gate};
