---
title: Video Controls Travel in a Stable Envelope
date: 2026-11-29
category: docs/solutions/architecture-patterns/
module: telepathy-core video sessions
problem_type: architecture_pattern
component: tooling
severity: high
applies_when:
  - A long-lived call carries optional feature messages that will gain new variants
  - Peers update on different schedules, such as app store releases
  - Several streams of the same kind can arrive on one connection
related_components:
  - session-manager
  - testing-framework
tags: [video-sessions, protocol, versioning, iroh, streams]
---

# Video Controls Travel in a Stable Envelope

## Context

Video controls share the call's control stream with audio and chat messages. The first generic design encoded each control as a closed speedy enum inside `ProtocolMessage`. A peer that met an unknown source, format, or descriptor field failed to decode the whole message, and the call controller ended the audio call. The revision byte lived inside the body, so it was only read after decoding had already succeeded. Separately, each receiving session accepted the next uni stream on the connection, so a late stream from an earlier session could fail a newer one.

## Guidance

`ProtocolMessage::Video` carries a `VideoEnvelope { session_id, revision, opens_session, body }`. Its fields never change. The body holds a `VideoMessage` (offer, ready, reject, stop) encoded at `VIDEO_PROTOCOL_REVISION`.

When a body cannot be read (unknown revision, unknown variant, trailing bytes, or oversize):

- If the session exists locally, end it with `Failed` and send Stop.
- Otherwise, reply `Reject(UnsupportedRevision)` only if the envelope opens a session.
- Otherwise, ignore it. Never replying to an unreadable reply keeps mismatched peers from looping.

Media streams carry a preamble with the session ID. One `InboundStreams` router per call accepts every uni stream, reads its preamble with a deadline, and hands it to the receiver registered for that session. Streams that name no waiting session are stopped with `VIDEO_STREAM_REFUSED`. A receiver that finishes normally stops its stream with `VIDEO_STREAM_CLOSED`, which the sender treats as a clean end.

Replacing `ScreenshareHeader` with the envelope changed `ProtocolMessage` itself, so the session ALPN moved to `telepathy/session/2`. Future video changes stay inside the body and need no ALPN change.

## Why This Matters

Optional features should fail as narrowly as possible. A newer peer adding camera video must not drop calls with older peers, and a timed-out share must not poison the next one.

## When to Apply

- Adding a video source, format, descriptor field, reject reason, or control: change the body and bump the revision.
- Adding any new kind of uni stream to the call connection: route it through the same preamble-based dispatch.

## Examples

`newer_video_offer_is_rejected_without_ending_the_call` drives a real direct call where the remote sends a body from a future revision. The local core answers with a reject, and a chat sent afterwards still arrives. `late_stream_from_an_earlier_session_is_refused_without_failing_the_waiting_one` covers routing on real Iroh streams.

## Related

- [Joined Video Session Teardown Keeps Sessions Safe for Reuse](joined-video-session-teardown.md)
- [Adapter-Safe Video Capabilities Separate Runtime Truth From Configuration](adapter-safe-video-capabilities.md)
