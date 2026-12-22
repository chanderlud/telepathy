# Events

Names from the `event="..."` field in `stderr`, then the `stdout` event types.

## Sessions and collisions

`session_collision_kept_new`, `session_collision_kept_existing`, `session_collision_deferred_candidate`, `session_collision_candidate_promoted`, `session_stopped`, `session_cleaned_up`, `session_error_critical` (with `error=Error { kind: TransportRecv }` and similar), `session_message_received` (`Ok(Hello…)`, `Ok(HelloAck…)`, `Ok(KeepAlive)`), `session_message_unexpected`, `session_rearmed_pending_outgoing`

## Offers

Each carries `offer.id`.

`accept_prompt_offer_expired`, `accept_prompt_offer_withdrawn`, `incoming_offer_expired_discarded`, `incoming_offer_withdrawn_discarded`, `session_candidate_offer_withdrawn`, `stale_offer_answer_ignored`, `call_offer_unanswered`, `hello_ack_timeout`, `withdrawn_offer_sent`

## Negotiation

`outgoing_negotiation_waiting_hello_ack`, `hello_ack_timeout`, `session_candidate_resolution_wait`, `accept_prompt_offer_expired`, `accept_prompt_transferred`, `simultaneous_dial_detected_winning`, `simultaneous_dial_detected_yielding`, `room_goodbye_during_negotiation_grace`, `room_join_received`, `room_duplicate_join_replacing_connection`, `room_cancelled_sending_goodbye`, `room_handshake_unexpected_message`

## Manager and transport

`manager_endpoint_setup`, `dial_initial`, `ignored_redundant_outgoing`, `incoming_connection`, `incoming_connection_failed`, `accept_incoming_failed`, `connect_succeeded`, `connect_failed`

`accept_incoming_failed` with `authentication failed` means the peer gave up mid-handshake. That is usually a redundant dial being closed, and often harmless.

## Frontend

`frontend_chat_backlog_overflow`, then `call_controller_frontend_unresponsive`. The frontend left too many chat deliveries unanswered, so the call ends with `FrontendUnresponsive` and the peer gets that goodbye reason.

Frontend callbacks never hold a call, a room or `shutdown()`. A hang there points at a device, the network or a CLI stall.

## CLI stdout

| Type | Values |
| --- | --- |
| `ready`, `statistics` | |
| `manager_active` | `{"Starting":null}`, `{"Active":null}` |
| `session_status` | `Connecting`, `Connected`, `Inactive` |
| `accept_call_prompt`, `accept_call_canceled` | Carry `request_id` |
| `call_state` | `Waiting`, `Connected`, `CallEnded`, `RoomJoin`, `RoomLeave` |
