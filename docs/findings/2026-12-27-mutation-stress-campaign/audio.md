---
title: Mutation and stress campaign, audio
date: 2026-12-27
module: telepathy-audio
tags: [mutation-testing, fuzzing, audio, sea, codec, cpal, jitter-buffer, player]
problem_type: runtime-error
---

# Mutation and stress campaign: audio

Scope: all of `rust/telepathy-audio` and `rust/telepathy-core/src/internal/media`, at
`a485f97b`. The machine has no sound device. Device behavior was tested through a cpal host
whose callbacks the test runs (`src/devices/scripted_device.rs`).

## Findings

| ID | Kind | Severity | Where | Summary | Status |
|---|---|---|---|---|---|
| MS-AUDIO-01 | Bug | Low | `sea/codec/chunk.rs`, `encoder_vbr.rs` | VBR settings with short periods panic or write chunks the decoder refuses | Fixed |
| MS-AUDIO-02 | Bug | High | core `media/audio.rs` | A call ends when the system moves its stream to another device | Fixed |
| MS-AUDIO-03 | Bug | Medium | `player.rs` | A sound whose device is lost never ends and leaks its thread and stream | Fixed |
| MS-AUDIO-04 | Bug | High | `sea/codec/encoder_base.rs` | Clipped audio puts the decoder out of step and plays as noise | Fixed |
| MS-AUDIO-05 | Bug | Medium | `player.rs` | WAV metadata is played as audio, and float files become noise | Fixed |
| MS-AUDIO-06 | Bug | Medium | `internal/traits.rs`, `io/input.rs` | A microphone with large callbacks or a high rate sends nothing | Fixed |
| MS-AUDIO-07 | Bug | Low | core `media/connections.rs` | Late and repeated packets count as lost again | Fixed |
| MS-AUDIO-08 | Bug | Low | `devices/cpal_host.rs` | The first frame of an underrun is never written, so the fade clicks | Fixed |
| MS-AUDIO-09 | Bug | Low | core `media/call_audio.rs`, `room/controller.rs` | The iOS audio session is deactivated before the streams close | Fixed by reading. The new order ran in the iOS Simulator |
| MS-AUDIO-10 | Bug | Low | `sea/encoder.rs` | An unread frame counter overflows after 24.9 hours | Fixed |
| MS-AUDIO-11 | Bug | Low | `io/mod.rs` | Two `unsafe impl`s rest on a claim about cpal that is no longer true | Fixed |
| MS-AUDIO-12 | Bug | Medium | core `media/audio.rs` | The iOS speaker override passes a value that is not a port override | Fixed from Apple's documentation. The option was read back in the iOS Simulator |
| MS-AUDIO-14 | Bug | Medium | core `media/audio.rs` | On Windows a call still ends when the default device changes | Suspected, open in [#218](https://github.com/chanderlud/telepathy/issues/218). Waits for cpal 0.19 |
| MS-AUDIO-15 | Bug | Low | `player.rs` | WAV files with an extensible format are refused | Fixed |
| MS-AUDIO-16 | Bug | Low | core `media/controls.rs`, `player.rs` | A volume that is not finite plays as noise and leaves open streams silent for good | Fixed |
| MS-AUDIO-17 | Bug | Low | core `types.rs` | Codec bits outside 2 to 8 make every peer refuse the call | Fixed |
| MS-AUDIO-18 | Bug | Low | `player.rs` | A sound at another rate than the device loses its end and its fades | Fixed |
| MS-AUDIO-19 | Bug | Low | `error.rs` | A buffer error hides its cause | Fixed |
| MS-AUDIO-20 | Bug | Low | core `media/audio.rs`, `media/device_thread.rs` | A hang-up is not heard while a device is opening | Fixed |
| MS-AUDIO-21 | Bug | Low | `player.rs`, core `media/audio.rs` | iOS aborts the app when a sound starts while the audio session changes | Fixed |
| MS-AUDIO-13 | Weak test | - | several | See [Tests](#tests) | Improved |

Solution notes:
[decoder out of step](../../solutions/runtime-errors/sea-decoder-loses-step-on-clipped-audio-2026-12-27.md) (01, 04),
[device stream events](../../solutions/runtime-errors/device-stream-events-and-their-owner-2026-12-27.md) (02, 03, 09),
[audio rings](../../solutions/runtime-errors/audio-rings-hold-time-not-samples-2026-12-27.md) (06, 07, 08),
[WAV chunks](../../solutions/runtime-errors/wav-samples-outside-the-data-chunk-2026-12-27.md) (05, 15),
[levels](../../solutions/runtime-errors/audio-levels-without-a-finite-gain-2026-12-27.md) (16),
[resampled sounds](../../solutions/runtime-errors/resampled-sounds-lost-their-end-2026-12-28.md) (18),
[iOS speaker](../../solutions/runtime-errors/ios-speaker-override-with-an-unknown-value-2026-12-28.md) (12),
[codec bits](../../solutions/runtime-errors/codec-bits-that-peers-refuse-2026-12-28.md) (17),
[device thread](../../solutions/runtime-errors/audio-device-opening-held-up-its-call-2026-12-29.md) (20) and
[iOS session](../../solutions/runtime-errors/ios-sound-started-while-the-session-changed-2026-12-29.md) (21).

### MS-AUDIO-01: VBR settings with short periods

**Mechanism.** The serializer packs each width as `width - residual_size + 1` in two bits. The
encoder first subtracts the side data from the bit budget, and with short periods or many
channels it then picks widths below `residual_size - 1`. The offset went negative. A budget
below zero also made the split of widths underflow in `usize`.

**Trigger.** Any of 453 combinations of channels, period, bits and effort that
`EncoderSettings::validate` accepts. The app cannot reach it with its current encoder settings.
Calls and ringtones use one channel and periods of 20, and a peer chooses only the bits, from
2 to 8. GLM swept that geometry on the reverted code, 854 settings, and found no failure. The
security audit's hardening list asked whether the encoder can emit such widths.

**Reproduction.** `sea_codec::vbr_chunks_decode_for_every_accepted_period_and_channel_count`
failed for 453 settings: 353 on `cannot pack value` and 100 on `attempt to subtract with
overflow`.

**Fix.** `517a5142`. The header's residual size drops to one above the narrowest width, and
the budget stops at zero. Decoders need no change.

### MS-AUDIO-02: a moved stream ended the call

**Mechanism.** cpal reports `DeviceChanged` after it has rerouted a stream that goes on. Its
macOS backend sends it when the default output changes, and its iOS backend when a headset
is unplugged. `is_stream_diagnostic` knew only `Xrun` and `RealtimeDenied`, so the call ended
with an audio device error on both sides.

**Reproduction.** The four `device_change` tests in `media::audio_streams` report the event
through the harness host during a call and an audio test. All four failed. The peer saw
`CallEnded("Audio device error", true)`.

**Fix.** `259e55c8`. A Mac was available on 2026-12-29, but its speakers were the only output. macOS
answered a change to the other one, a group of two headsets that were not connected, with success
and kept the speakers. So the change of the default during a call is still not tried on macOS or iOS.

### MS-AUDIO-03: a lost device kept its sound forever

**Mechanism.** The player's error callback only logged. Its writer waits for room that only
the data callback makes, and the task waits for `output_finished`, which only the data
callback's fade sends. A lost device never calls back. A cancel ended the writer but not the
task, so the stream stayed open.

**Reproduction.** `player::tests::a_lost_device_ends_the_sound_and_closes_its_stream`: the
stream was still open 10 s after `DeviceNotAvailable`.

**Fix.** `f6201489`. Kimi reported the same mechanism as A2.

### MS-AUDIO-04: the decoder lost step on clipped audio

**Mechanism.** See the solution note. A second path led to the same result with a VBR effort
above zero: when the guards refused every scale factor, the search returned its initial empty
predictor and the residuals left in its scratch buffer. In one case those had five bits and
were packed into four.

**Trigger.** A microphone that clips, at the settings every call uses. Tones clipped at 1.5
times full scale drifted from the third chunk, 30 ms into the tone. Before the fix, for 238
tones from 100 Hz to 12 kHz over one second each at 5 bits:

| Encoder | Clipped at | Tones that drifted | SNR of the first few |
|---|---|---|---|
| CBR | 2x | 33 | 7.1, -0.6, -1.5 and -2.8 dB |
| CBR | 3x | 17 | 10.7, -1.2, -2.6 and -2.4 dB |
| VBR, effort 0 | 2x | 27 | -0.4, -2.3, 8.0 and -1.3 dB |
| VBR, effort 0 | 3x | 17 | 16.7, 0.4, -1.9 and -2.3 dB |

After the fix no tone drifted in any of the 18 combinations of mode, bits and gain.

**Reproduction.** `sea_codec::decoder_stays_in_step_with_the_encoder_on_clipped_tones`. The
`encode` fuzz target found it first.

**Fix.** `fc8ab0cb`. The output is unchanged while the weights stay in range: the older golden
hashes still hold, and the CBR hashes of `every_layout_stays_in_step_and_keeps_its_output`
are the same on `a485f97b`.

### MS-AUDIO-05: WAV chunks

**Mechanism.** The reader assumed a 44-byte header and took the rest of the file for samples.

**Reproduction.** `player::tests::wav_samples_are_read_from_the_data_chunk_only` and
`wav_files_without_a_usable_chunk_are_rejected`.

**Fix.** `452b3b63`. A length of zero means the rest of the file, as in ffmpeg. Kimi reported
it as A1.

### MS-AUDIO-06: rings sized in samples

**Mechanism.** See the solution note.

**Trigger.** A callback of more than 2,400 frames, or a resampler request above that, which a
384 kHz microphone reaches because calls resample it to 48 kHz. cpal says that ALSA hardware
usually takes periods of 512 to 2,048 frames, so common devices stayed just inside the limit.

**Reproduction.** `devices::cpal_host::tests::capture_delivers_all_audio_for_every_device_rate_and_callback_size`
got no frame at all for six of seven devices. `playback_absorbs_a_burst_of_frames_at_every_device_rate`
lost 1,920 samples at 96 kHz.

**Fix.** `933ca7ec`.

### MS-AUDIO-07: loss counted twice

**Mechanism.** `pop_due` counts a gap when its turn comes. `audio_output` counted the packet
again when `insert_audio` refused it, and it counted repeated packets that had been played.

**Reproduction.** `media::connections::tests::packets_that_are_not_played_count_as_lost_once`,
over a real loopback connection.

**Fix.** `c076812b`. The figure is only shown.

### MS-AUDIO-08: a click before each fade

**Mechanism.** `while let (Some(frame), Some(sample)) = (frames.next(), samples.next())`
evaluates both sides, so it consumed the frame after the last sample and left it unwritten.

**Reproduction.** `devices::cpal_host::tests::playback_fades_in_and_out_around_an_underrun`.

**Fix.** `4d451857`.

### MS-AUDIO-09: iOS session teardown

`CallAudio::stop` and `cleanup_room_controller` dropped the `AudioSession` while streams were
open. Apple [documents](https://developer.apple.com/documentation/avfaudio/avaudiosession/setactive(_:options:))
that this stops the running audio, deactivates the session and returns a busy error, so every
hang-up would log a failure. `63f59c21` closes the streams first. Its message says wrongly
that the session stays active. Kimi reported the call half as MV1.

**In the iOS Simulator**, iOS 27.3 on 2026-12-29, a hang-up logs no failure with the new order. It
logs none with the old order either. The session was then deactivated 75 ms before the first stream
stopped, and the Simulator accepted that. So the failure itself rests on Apple's documentation, and
only an iPhone can show it.

### MS-AUDIO-10 and MS-AUDIO-11

`d7e3c8d3` removes the encoder's and the decoder's frame counters. The mutants that broke them
survived because nothing reads them. The encoder's `u32` panics after 24.9 hours in a build
with overflow checks. `da4ab6a6` removes `SendStream`. cpal asserts at compile time that its
stream is `Send` and `Sync` on every backend, and the wasm build compiles without the wrapper.

### MS-AUDIO-12: iOS speaker override

**Mechanism.** `configure_audio_session` called `overrideOutputAudioPort:` with 1. The only
values of `AVAudioSessionPortOverride` are 0 for none and the four-character code `spkr`, so
iOS had nothing to act on, and the result was ignored. Calls then play through the earpiece of
an iPhone. The commit that added the call, `ee8c98e0`, says that it "tries to override to
speaker phone". The same functions passed `&error`, a shared reference, for a pointer that
Objective-C writes to.

**Fix.** `a4441454`. The session now sets the category option `DefaultToSpeaker`, and the
error pointers are mutable. Apple recommends the option for a lasting choice, because a route
change ends an override. The override would also take the audio away from connected headphones
([override](https://developer.apple.com/documentation/avfaudio/avaudiosession/overrideoutputaudioport(_:)),
[QA1754](https://developer.apple.com/library/archive/qa/qa1754/_index.html)).

**In the iOS Simulator**, an iPhone 17 with iOS 27.3 on 2026-12-29, the session was read during a call:

| | Category | Options | Output | Input |
|---|---|---|---|---|
| Before a call | SoloAmbient | 0 | Speaker | none |
| Call, code before `a4441454` | PlayAndRecord | 0 | Speaker | MicrophoneBuiltIn |
| Call, after it | PlayAndRecord | 8, `DefaultToSpeaker` | Speaker | MicrophoneBuiltIn |

The option arrives. The Simulator has no earpiece and plays the old code through the speaker too, so
it cannot show the difference that the user hears.

**Not verified.** No iPhone was used. Apple's pages disagree about headphones: QA1754, the page on
the override and the SDK header say that the option gives way to them, and
[its own page](https://developer.apple.com/documentation/avfaudio/avaudiosession/categoryoptions-swift.struct/defaulttospeaker)
says that it does not. Nobody has checked where the audio goes with headphones or a Bluetooth
headset connected. A test on an iPhone should cover a call with and without each of them, and the
echo that the other side hears from the speaker.

### MS-AUDIO-14: default device changes on Windows (open)

**Mechanism.** cpal opens a default device through `DEVINTERFACE_AUDIO_RENDER` or
`DEVINTERFACE_AUDIO_CAPTURE`. Microsoft documents that Windows moves such a stream to the new
default device by itself since Windows 10 version 1607
([automatic stream routing](https://learn.microsoft.com/en-us/windows/win32/coreaudio/automatic-stream-routing)).
cpal 0.18.0 and 0.18.1 report `DeviceChanged` then. 0.18.2, which the app uses, reports
`StreamInvalidated` and lets its stream go on, and the app ends the call. The unreleased part
of cpal's changelog reverts that change "as it was misinformed". A user reported in
[cpal #1183](https://github.com/RustAudio/cpal/pull/1183) that rerouting an output works on
Windows 11.

**What a fix takes.** A cpal that reports `DeviceChanged` again. `is_stream_diagnostic` already
keeps the call then, so the app needs no change of its own for this. There are three ways to
get it:

1. Wait for cpal 0.19.0, which was not out on 2026-12-29. [#218](https://github.com/chanderlud/telepathy/issues/218) tracks the upgrade. The
   change is [cpal #1350](https://github.com/RustAudio/cpal/pull/1350). The release also renames
   `StreamTrait::play` and merges the callback types, so `cpal_host.rs`, `player.rs` and the
   scripted device need changes.
2. Pin cpal to a commit that is 0.18.2 with only that change reverted.
3. Go back to 0.18.1, which loses other fixes of 0.18.2, among them a panic when a stream
   whose device is lost is dropped.

Ignoring `StreamInvalidated` on Windows is not safe, because cpal also reports it when Windows
has taken the stream's resources away and the stream has ended. Whichever way is chosen, a
Windows machine has to show that a call goes on when the default output and the default
microphone change, also to a device with another sample rate. A device that the user selected
does not move, and its loss still ends the call. GLM pointed out this gap.
### MS-AUDIO-15: extensible WAV formats

ffmpeg and others write format code 0xFFFE for more than two channels and put the real code
in the subformat. The reader refused these files. Since `69ef5148` it takes the code from the
subformat. `wav_samples_are_read_from_the_data_chunk_only`
covers 16-bit and float samples. WAV files with 24-bit samples are still refused.

### MS-AUDIO-16: levels that are not finite

The tooling area passed this on as MS-TOOLING-29, for the setters that the Flutter bridge
reaches. The CLI refuses such a level itself since `bbf9321d`.

| Setting | Infinity | NaN |
|---|---|---|
| Input volume | Full-scale noise for the peer | Silence |
| Output volume | Full-scale noise, then NaN after the next level | Silence, also after the next level |
| Threshold | The microphone goes quiet after 400 ms | Silence is always sent |

**Trigger.** A broken stored setting. The sliders give finite values, so no normal use was
found that reaches it.

**Reproduction.** `media::controls::tests::a_level_without_a_finite_gain_is_refused_and_leaves_no_trace`
failed with NaN for all three gains.

**Fix.** `488639fa`. The sound player refuses such a volume too.

### MS-AUDIO-17: codec bits that peers refuse

**Mechanism.** `CodecConfig::within_limits` clamped only the encoder effort. The number of
residual bits went into the audio header as it was, and `AudioHeader::is_valid` refuses fewer
than 2 or more than 8 on the other side. Rooms are not affected, because they use fixed codec
options.

**Trigger.** A stored setting outside the range. `loadCodecConfig` in the app passes it on
unchecked, while the slider shows it clamped, so the user sees nothing wrong. The slider and
the CLI set only valid values. The calls area found this by reading.

**Reproduction.** `media::audio::tests::peers_accept_the_header_whatever_bits_the_frontend_sets`
failed with NaN bits in the header.

**Fix.** `a07964da`, in `types.rs`, which belongs to the video area.

**Settings page.** For a stored value that is not a number, the page showed 8.0 while the core
used 2.0, because `clamp` in Dart turns NaN into the upper limit. Kimi found this in its review
with a widget test. The Flutter area fixes it in `lib/`, and the page is wrong until that fix is in.

### MS-AUDIO-18: resampled sounds lost their end and their fades

**Mechanism.** The FFT resampler gives the sound out half a block late and keeps an incomplete
last block. The player counted its position from the resampler's first frame and stopped at the
last sample of the file. It also took the length of the fades from the frames of the file, while
the position counts those of the device.

**Trigger.** Every shipped sound on a 48 kHz device, because they all have 44.1 kHz. From 44.1 to
48 kHz a mono sound came 320 frames, or 6.7 ms, late. Of 9,600 samples, 208 more output frames
were missing at the end, so 11 ms of the sound were not played. The fade-out was cut off, and in
a sound of less than 0.7 s the fade-in was over before the sound began. The unit of the fades
matters most at rates far apart. From 8 to 192 kHz they were 24 times too short, and in the other
direction 24 times too long.

**Reproduction.** `player::tests::a_sound_keeps_its_length_and_its_fades_at_every_rate` checks the
exact length and the levels for both directions of the rate, mono and stereo, a sound shorter
than a block and the device's own rate. The first version of this test failed with 10,240 of
10,448 frames.

**Fix.** `0d9ed079` skips the delay and empties the resampler after the last sample. Kimi found two
faults that it left, and measured both. `31c62f54` fixes them:

- The resampler's last block was written whole, with silence after the end of the sound. 9,600
  frames from 8 to 192 kHz gave 236,160 frames instead of 230,400, and 37 frames gave 5,760
  instead of 888. The output now ends at the length of the sound, rounded up to a frame.
- The fades still had the length of the file's frames, and the first test expected the same. They
  now last a hundredth of the output.

On the code before `31c62f54` the new test failed for every pair of different rates and passed at
the device's own rate. Frames are counted in whole numbers now, so a sound of more than 2^24 output
frames, 5.8 minutes at 48 kHz, has its fade-out again. That was a candidate below before.

### MS-AUDIO-19: a buffer error without a cause

`ProcessingError::Buffer` returned no source and printed the debug form of its cause, unlike the
other variants. No valid call reaches this error. The table in
`error::tests::errors_say_what_failed_and_keep_the_reason` failed for it. Fixed in `09a59bae`.

### MS-AUDIO-20: a hang-up waits for a device that is opening

**Mechanism.** `setup_input` and `setup_output` opened the device on the task of the call. The call
into the driver blocks, so the `select!` that hears a hang-up was not polled before it returned, and
a worker thread of the runtime was blocked with it. The query for the microphone's rate and the
close of a stream ran on those tasks too.

**Trigger.** A driver that takes long to open. On macOS that was the first call of every user, until
MS-FLUTTER-75 moved the microphone prompt in front of the call. What is left is a driver that
stalls.

**Reproduction.** Two CLI peers, with `stall_callback` for `audio_input_open` at the caller. The
callee accepted at 09:04:29.94 and the caller hung up at 09:04:33.9. `end_call` gave up after its
five seconds, and the callee heard the end at 09:04:48.06, 40 ms after the stall was released.

**Fix.** `6d33f23c`, and `f87f5aee` after its review. One thread makes the calls into the driver for
direct calls, rooms and audio tests, one after the other (`DeviceThread` in
`media/device_thread.rs`): the query for the microphone's rate, the change of the iOS audio session,
the open of each stream and its close. The task that asked waits for the answer without blocking.

- **While a device opens.** A direct call ends by a hang-up, by the caller's withdrawal and with
  its session, which a block, a removed contact, another identity and a shutdown end. It ends as
  it would just after its devices had opened, so the peer gets the goodbye and the slot is free at
  once. An audio test hears its end. A room hears its cancellation and the shutdown, which its
  `select!` named before and could not reach.
- **The peer's end while a device opens.** The call reads its control stream meanwhile. The
  peer's goodbye, the withdrawal of the offer the call answered, an answer to another offer and a
  connection that closed end it as they end a connected call, with the same message, and the
  frontend hears no `Connected`. The controller and the wait for the devices share that code.
  Up to four other messages wait. The controller reads them once the devices are open, and after
  a hang-up of the user the session reads them, each once and in the order the peer wrote them.
  What the peer wrote before its own goodbye ends with the call. A peer that leaves in the
  instant of the answer can now end the call before `Connected`, also with devices that open at
  once. The frontend knew that order from a caller's withdrawal on another connection.
- **A room member's speaker.** The room opens it beside its other work, so another member can
  leave, and a stream error or a hang-up is handled, while it opens. Speakers still open one
  after the other. A member that leaves first is taken out at once. Its session reads the
  goodbye before the admission and tells the room, which gives the speaker up. The member gets
  no goodbye back, as after its admission.
- **A stream that opens late.** When its call has ended, the stream is closed on the device thread
  as soon as the driver returns. Its channel to the network is closed and its error callback is
  retired before that, so nothing of it is sent, played or reported.
- **The iOS audio session** is activated and deactivated on the device thread, in the order of the
  calls. It is deactivated behind the last stream of its call, also one that opens late.
  `lock_session_change` is taken inside the two session functions alone, on that thread.
- **A panic of the driver** goes on in the task that asked, so the guards of MS-ROOMS-24 and
  MS-ROOMS-25 work as before.
- **A driver that answers in time** sees the same order of calls. A call waits up to three seconds
  for its streams to close before it reports its end, as it did when the close ran on its task.
  Behind an open that nobody waits for any more it does not wait.
- **A thread that cannot be started.** The call fails with "Audio could not be started", and the
  peer hears of an audio device problem. A close that was asked for stays queued for the thread
  of the next call. The task that asked makes no driver call and closes no stream.
- **What does not use the thread.** The sound player opens its output through `spawn_blocking`
  in `player.rs`, so a ringtone whose open hangs still keeps the runtime from exiting. The list
  of devices is read in place by the caller and opens no stream. The browser has no such thread
  and opens as before.

**The time limit.** A device that has not answered after twelve seconds ends its call. The user
reads "The microphone did not respond" or "The speaker did not respond", and the peer hears of an
audio device problem.

| What takes long | How long | Source |
|---|---|---|
| A Bluetooth headset on Windows whose open waits for the hands-free link | 1.1 to 2.3 s | [Handy #2678](https://github.com/cjpais/Handy/issues/2678) |
| `IAudioClient::Initialize` of WASAPI | several hundred milliseconds, sometimes several seconds | [Stack Overflow](https://stackoverflow.com/questions/44761387/iaudioclientinitialize-sometimes-take-several-seconds-to-return) |
| Deactivating the iOS audio session while audio plays | about 0.5 s | [Stack Overflow](https://stackoverflow.com/questions/18419249/ios-audiosessionsetactive-blocking-main-thread) |
| An ASIO driver that is released | a second or more | [Audacity forum](https://forum.audacityteam.org/t/slow-load-after-asio-build-windows-7/15008) |
| PipeWire after a login, where the wiki recommends a delay before the first use | five seconds | [NixOS wiki](https://wiki.nixos.org/wiki/PipeWire) |
| Core Audio on iOS before it aborts a start that hangs | nine seconds | MS-AUDIO-21 |
| A callee's wait for the answer to its prompt, and a room's dial | ten seconds | `HELLO_TIMEOUT`, `ROOM_DIAL_TIMEOUT` |
| A caller's wait for its answer | twelve seconds | `HELLO_TIMEOUT` plus `OFFER_ANSWER_MARGIN` |

- **Twelve and no less.** The setup of an accepted call ends after ten seconds as an unanswered
  offer, with "The connection timed out"
  (`a_setup_that_waits_too_long_ends_the_accepted_call_as_unanswered`). With ten seconds for the
  device as well, a setup that waits for the device ended with one message or the other. Twelve
  is the caller's wait, which exists for the same reason.
- **macOS** holds the call that opens the microphone while it asks the user for it. The Flutter app
  asks before the call since MS-FLUTTER-75, and the CLI still asks there. On macOS the limit of
  that one call ends when the call starts. The query for the rate, the change of the audio
  session and the wait behind another driver call have the twelve seconds there as everywhere. A
  hang-up is heard all the same. That macOS asks when the stream is created and not when the
  device is queried was read and not tried here.
- **The browser** asks inside its own setup, which this limit does not cover.

**A driver that never returns** keeps one thread. The next call waits behind it for as long as it
would wait for its own device, because a headset that the user gave up on after two seconds is
ready a second later. Once the call that hangs has taken twelve seconds, every later call is
refused at once. A call that gives up, at once or after its own wait, names the device the driver
is busy with: "The speaker did not respond" behind a speaker that hangs, also when the call asked
for its microphone. A change of the iOS audio session counts as the microphone's.

**Tests.**

- `media::device_thread::tests`, 14 unit tests: the order of the calls, the limit to the
  millisecond, a limit that ends with the start of the call, a call that nobody waits for any
  more, a caller behind a driver that hangs and the device it is told, a panic, the three seconds
  for a stream that closes slowly, and a process that can start no thread.
- `media::call_audio::tests`, 9 new unit tests with devices that the test holds up: both messages
  after twelve seconds, a microphone that asks the user while it opens, a microphone that does
  not tell its rate, a microphone that opens after its call has ended, and the next call behind a
  microphone and behind a speaker that hangs, before and after the limit. The clock of the tests
  is stopped where a limit is measured. The limit of the microphone's open is a field of
  `AudioDevices`, so the tests run both kinds on every system.
- `media/opening_devices.rs`, 19 tests. Nine with real clients end a call by this side: a hang-up
  as caller and as callee, a block, a removed contact, another identity, a shutdown, an audio
  test, a room at shutdown and a room behind a microphone that hangs. Two with real clients have
  the peer hang up, as caller and as callee. Eight have a scripted peer: each of the six goodbye
  reasons, a withdrawal, an answer to another offer, a closed connection, messages that reach the
  call once it is connected, a goodbye behind four messages, an offer that the session answers
  after a hang-up, and an offer before the peer's goodbye that nobody answers. Each end comes
  within three seconds with the device still held.
- `room::controller::tests`, 3 new unit tests: a member leaves while the speaker of another
  opens, a member that leaves while its own speaker opens is refused at once and opens none, and
  a second join on a connection whose speaker opens is refused.
- `a_member_that_leaves_before_its_admission_leaves_the_room_at_once` in
  `session::room_handshake::tests`, with the room's answer before and after the leave.
- `shutdown_ends_a_room_whose_audio_input_is_parked` in the CLI tests.

**Tests that parked a device to hold a state.** Eight tests of the core and one of the CLI used a
device that does not open, or a room controller that waits for one, to keep a call or a shutdown
waiting. That no longer holds anything.

| Test | Change |
|---|---|
| `a_cancelled_join_returns_once_its_room_has_released_the_slot` | It asserted that the join waits for the microphone. It now asserts that the join returns with the microphone still held |
| `aborted_room_admission_discards_latched_start_call_permit`, `stale_room_goodbye_during_rejoin_negotiation_survives_until_peer_affirms` | Their hang-up returns while the speaker still opens. The second one is replaced, see the review below |
| `manager_iteration_change_during_input_setup_preserves_hangup` | It took a hang-up that waits for proof that the room was still there, and failed in 2 of the 35 mutant runs. It now reads the slot |
| `retried_shutdown_still_joins_a_room_controller_a_cancelled_shutdown_was_joining`, `redriven_call_waits_for_superseded_accepted_call_instead_of_busy` | A microphone that closes slowly holds the controller or the call, for up to three seconds |
| `a_hang_up_on_a_waiting_connection_ends_an_answered_call` | The call now has to end before the speaker is released |
| `a_join_cancelled_at_any_step_releases_the_slot_and_the_microphone` | The microphone of a cancelled join closes shortly after the join has returned. Half of the rounds use noise suppression, so that the first steps still reach the controller |
| `sigint_interrupts_shutdown_while_audio_input_is_parked` in the CLI | Now `shutdown_ends_a_room_whose_audio_input_is_parked`: the shutdown ends by itself |

- **A race the mutants showed.** `a_stream_that_fails_when_nobody_reads_errors_ends_the_call` kept
  the reader of the errors alive until the microphone was open, as a temporary of the same
  statement. The microphone fails while it opens, which now takes a thread and a moment longer, and
  3 of 11 runs found the reader. The test drops it first.
- **A cancelled join that reported a room.** The join and its controller both hear the
  cancellation. When the controller gave up first, the join took that for a failed setup and
  returned the room's id. `a_cancelled_join_returns_once_its_room_has_released_the_slot` failed
  that way in one of the 35 mutant runs, under a mutant that could not have caused it. The
  `select!` of the join now looks at the cancellation first.

**Mutants.** 36 by hand, 35 caught: the driver call made on the task, no limit, a limit of 10 s and
of 30 s, no refusal behind a driver that hangs, a refusal from the first moment and an exclusive
bound for it, a call made although nobody waits, a call that hangs never or always taken for one
that nobody waits for, a close limit of 1 s and of 30 s, a close that always or never waits, a
stream closed in place, the newest call first, a thread for every call, a panic that is not passed
on or ends the thread, the wrong device named, the generic message, an error that is no audio
error, the query on the task, a call that does not listen while it opens, each of the three ends
not heard, no goodbye, a withdrawal answered with a goodbye, an audio test and a room that do not
listen, a call, a failed setup and a room that do not wait for their streams, and a cancelled join
that does not look at the cancellation first. Not caught: a call that was answered and is still
marked as one that nobody waits for. It matters only between the answer and the next instruction
of the thread.

**Review of `6d33f23c`.** Two reviewers read the fix. `f87f5aee` has what they found.

- **The peer's end was not heard (Kimi, medium).** Alice hung up while Bob's speaker was held.
  Bob stayed in the call for the three seconds of the probe and heard the end only when the
  speaker was released. With a driver that hangs that was twelve seconds, and on macOS without
  end. `a_callee_whose_caller_hangs_up_while_the_speaker_opens_is_out_of_the_call_at_once` is
  that reproduction, and ten of the tests above fail without the read.
- **A thread that could not start (Kimi, medium).** `enqueue` then made the queued driver calls
  on the task that asked, where a call that hangs holds a worker again. Under
  `prlimit --nproc=1:1` a stream closed on `main`, and a held call never returned. The test
  `without_a_thread_no_call_is_made_and_no_stream_closes_on_the_caller` runs its checks in a
  second process of itself, in which `RUST_MIN_STACK` asks for a stack that no address space
  holds, so that every thread fails to start with or without privileges. The same checks pass
  under the reviewer's `prlimit`.
- **The wrong device (GLM, low).** A refusal behind a speaker that hung read "The microphone did
  not respond". Every job now has its device.
- **macOS (GLM, low).** The microphone's missing limit also covered the query for the rate, the
  session change and the refusal behind a call that hangs. Behind any driver call that hung,
  every later call on macOS would have waited without end and without a message.
- **The room (the lead's question).** A member's speaker opened inside the controller's loop, so
  the room handled nothing else for up to twelve seconds, and a member's goodbye was read only
  after its admission.
- **Three tests that relied on the old order.** The first full run of the integration suite
  failed three tests. `a_call_moves_to_the_replacement_session_without_ending` and
  `sess_03_a_call_ends_when_the_peer_gave_way_to_an_offer_the_user_withdrew` had a scripted peer
  end the call right after the answer and expected `Connected` before the end. The call now
  hears that end while its devices open, so both wait for `Connected` first.
  `stale_room_goodbye_during_rejoin_negotiation_survives_until_peer_affirms` held a member's
  session with a speaker that does not open, so that it did not read a goodbye and an offer. A
  session reads them now. The test is
  `a_member_that_left_while_its_speaker_opened_is_answered_when_it_joins_again`: the member has
  its peer back with the speaker still held. The grace that the old test was named for is tested
  by `a_room_offer_waits_for_the_answer_behind_a_goodbye`, as MS-CALLS-18 found.
- **Records (GLM, low).** What does not use the thread was not said, and two rows of the table
  said more than their sources. `an_audio_test_that_is_ended_while_the_microphone_opens_ends_at_once`
  slept 200 ms. It now polls the second test once. That showed that the end of the second test
  can come while its speaker opens, so the test waits for the microphone to close.

**Mutants after the review.** 35 by hand, 35 caught, one of them after its test was corrected:
the queue worked on the caller, a queue that stays marked as worked, queued jobs dropped at
once or with the queue, a close that waits without a thread, a call that ignores the missing
thread, the caller's own device named, a running job and a close without a device, a start
limit that covers the call, that is not refused or that waits a thousand times as long, the
open's limit for the query and the reverse, the speaker named as microphone, the two messages
swapped, an error that is no audio error, no read while opening, a read without a bound, what
was read lost at the open or at the hang-up, given back in reverse or kept after the peer's
end, a closed connection not heard, a withdrawal and an answer to another offer that do not
end the call, a goodbye reported as local, a leave that keeps the opening speaker, a second
join while opening, an entry that stays after the admission, a dropped admission that is
silent, a give-up that is not watched, and a handshake that does not read, does not tell the
room or answers a member that left. The one that passed at first gave the query the open's
limit. `a_microphone_that_does_not_tell_its_rate_ends_the_plan_after_twelve_seconds` started
with a stopped clock, which ran into the limit before the driver had the query. It now stops
the clock once the driver has it.

**Second review of `f87f5aee` (KIMI-A20-03).** `e62a290d`.

- **What the reviewer saw.** The room took a speaker that had opened without looking again at
  the token of its leg. A leave cancels that token and takes it out of the list of opening legs,
  and the opened speaker carried none. With one `yield_now()` behind the `select!` of
  `open_speaker`, a member that joined and left at once stayed in the room: `Waiting`,
  `Connected`, `RoomJoin` and no `RoomLeave`.
- **How far it went at `f87f5aee`.** Nothing is awaited between that `select!` and its return,
  and the `select!` looks at the token first, so the room took a speaker in the same poll that
  opened it and the order did not occur. It held by those two details alone. One part did occur,
  also before `f87f5aee`: `Connected` came before the answer to the join, so a session that had
  stopped waiting left a `Connected` behind for a room with nobody in it.
- **Fix.** The leg carries its token to the opened speaker, and the room drops the leg of a
  cancelled token before it touches the list, a stream or the frontend. A token that is not
  cancelled is still the entry of its connection, so a leg that left never takes the entry of
  the member's next join. The answer to the join comes first. A session that does not take it
  gets no stream and no entry, its connection is closed as before, and the frontend hears
  nothing. The withdrawal of an accepted offer (`a567e6cc`) reaches the room as the same leave
  as a goodbye, and the handshake's test sends both.
- **Tests.** `a_member_that_leaves_once_its_speaker_has_opened_is_not_left_in_the_room` waits,
  without giving the controller a turn, until the device thread has closed a stream behind the
  member's speaker, and then queues the leave and the member's next join on the same
  connection. With no turn in between, the first leg is refused and nothing is heard of it.
  With one turn, the room may admit it, and then reports its leave. In both, the next leg is
  admitted and one speaker stays open. `a_member_that_leaves_while_its_speaker_opens_is_refused_at_once`
  now queues the next join before the room has dropped the first leg, and the leave of that
  next leg still refuses it. `an_admission_that_nobody_takes_leaves_the_room_as_it_was` now
  asserts that the frontend heard `Waiting` alone and that the speaker is closed.
- **Mutants.** 11 by hand. Seven are caught: the old check with the reviewer's yield, the old
  check with the speaker looked at before the token, a leg that left taking the entry of the
  next one, `Connected` before the answer, an untaken admission that goes on or keeps its
  connection, and a leave that does not cancel. Two are the fix with the yield and with the
  speaker first, which must pass and do. Two pass that should not. The old check alone passes,
  because the order cannot occur without one of the two changes above. The check for a pending
  hang-up before the answer passes without, because a hang-up also cancels the room, which the
  loop sees first. It matters only for a hang-up from another thread between two lines.

**Measured.** With devices that open at once, in a debug build, the median of 500 setups rose
from 0.12 ms to 0.42 ms, and that of a setup with its stop from 0.19 ms to 0.55 ms. Two runs each
agreed within 0.03 ms.

**What stays.**

- A call keeps four messages of the peer while a device opens. A goodbye behind more than four
  is read when the device has opened, or the call ends after the twelve seconds.
- The driver opens one speaker at a time. A member whose speaker waits behind one that hangs
  joins when that one has opened, and a speaker that does not open in twelve seconds still ends
  the room for everyone.
- Streams that are open when the driver hangs stay open until it returns, because their close
  waits behind the call that hangs.
- When no thread can be started, the streams of the call that ended stay open until the next
  call or audio test starts one. No test covers that later thread, because the test process can
  start none at all.
- On macOS the open of the microphone has no limit once it has started.
- The list of devices and the sound player still call the driver on their own task or thread.
- The limit of the session change cannot be tested on Linux, where that call does nothing.
- The fix was written with devices that the tests hold up. Core Audio was used afterwards, see below.
  The limit rests on the reports above.

**On macOS 27.3.1 and in the iOS Simulator**, iOS 27.3, on 2026-12-29 at `9ff3b1c7`. Clippy is clean for
`aarch64-apple-ios-sim` and shows the seven known warnings on macOS. 685 unit tests of the audio and
core crates and the 269 integration tests of `media::` and `call::` pass on macOS. The app was then
built from a copy that logs each step of the device thread and can delay the open of the microphone.
Nothing had to be fixed.

| What was done | iOS Simulator | macOS |
|---|---|---|
| A call placed and hung up, and a call taken that the peer ends | The streams close, then the session is deactivated | The streams close |
| 13 calls hung up 0.1 to 1.6 s after the button | All end on both sides. Nine opened audio, and each activation has its deactivation | |
| A hang-up while the microphone takes 4 s | The peer hears it at once. The microphone opens, closes 1 ms later, and the session is deactivated behind it | The same, without a session |
| A call or an audio test behind a microphone that still opens | It gets its own session, activated after the deactivation of the one before | |
| A microphone that takes 15 or 16 s | After 12 s "The microphone did not respond", and the session is deactivated once it has opened | No limit. A hang-up after 14 s is heard at once |
| A room whose member leaves and comes back | The stream of the member closes. All others close before the session is deactivated | The same, without a session |
| A call hung up while another peer calls without a pause, ten times | The next call was up each time, 20 activations and 20 deactivations | |
| Audio tests ended from 0 to 1.5 s after their start | Eight end. The one ended at once opened nothing | Two end |

The system log had no hung audio and no complaint about a deactivation with running I/O. The
Simulator does not refuse such a deactivation (MS-AUDIO-09). A sound that still plays at the hang-up
keeps its stream open for about a second more, so an iPhone may refuse it there and leave the session
active.

macOS had refused the microphone to the account. The app calls nobody then, so the calls on macOS were
placed in the core, past the app's own question, and sent silence.

**On 2026-12-30 the later code ran on the same systems**, on macOS at `07641833` and in the Simulator at
`8f998606`, which both hold `f87f5aee` and `e62a290d`. The unchanged code was built and started on macOS. The rest
was done with a copy that can hold the open of the microphone or of the speaker. On macOS that copy also skips
the app's own question for the microphone, so the buttons of the app could be used. The other side was a CLI
peer, Ada, and for rooms a second one, Bob. Nothing had to be fixed.

| What was done | macOS | iOS Simulator |
|---|---|---|
| A call in each direction, hung up by each side | The app was idle after 0.2 to 0.4 s | After 0.2 to 0.8 s |
| Ada ends a call while the microphone takes 5 s, in each direction | The app was idle after 0.4 s and showed no message | The same |
| The next call behind that microphone, which takes 5 s itself | It was up 7.6 s after its acceptance | 7.4 s |
| A speaker that never answers | After 12.3 s "The speaker did not respond". Ada reads "Audio device error" | The same after 12.4 s |
| A microphone that never answers | Not tried, it has no limit there | After 12.3 s "The microphone did not respond" |
| Another call while the driver still hangs | It ends 0.2 s after its acceptance with the same message | The same |
| The first call once the driver answers | Up after 0.4 s | After 0.4 and 0.6 s |
| Bob leaves a room 2 s after he joined, while his speaker takes 5 s, six times | 0.4 s later the app showed 2/3 online | The same |
| He joins again, three times after that speaker has opened and three times before | 3/3 online each time | The same |

If Bob joined again while his first speaker still opened, his answer came after 0.2 s, and the app showed him
after 7.4 s, when both had opened. In the Simulator each session was deactivated behind the last stream of its
call and before the next one was activated.

### MS-AUDIO-21: a sound that starts while the iOS session changes

**Mechanism.** Activating the audio session with a microphone replaces the output device, which took
9 to 16 ms in the Simulator. A sound whose stream starts in that time starts on the device that is
going away. Its start and the activation both hang, and after nine seconds Core Audio ends the
process with "Start: RPC timeout. Apparently deadlocked. Aborting now."

**Trigger.** A contact who answers while the outgoing sound is starting, about 0.3 s after the call
was placed. Any other sound that starts as a call or room opens its audio can do the same.

**Reproduction.** A call in the iOS Simulator was accepted at once, stayed at "Connecting" and
aborted the app. Twelve more such calls did not, because the window is so short. Then the app was
started afresh for each run and played the outgoing sound 358 to 430 ms after a muted audio test
began. 16 of 19 runs hung. In the log of 18 of them, the 15 that hung had started the output before
the new device was ready, and the other three after it. No test covers it, because only iOS has a
session.

**Fix.** `ced19bd0`. On iOS a sound starts its stream and the session changes under one lock. None of
31 runs with delays of 310 to 430 ms hung. Whether an iPhone hangs the same way is not known. Its audio
devices belong to a system process, and those of the Simulator to the app.

**Stopping a sound does not hang.** The lock is not held while a sound's stream closes, which happens
about a second after the sound was cancelled. PR #212 saw one abort during a call in the Simulator with
"Stop: RPC timeout. Apparently deadlocked", so this was tried at `a9f776eb` on 2026-12-29, with a fresh
app for each round. The place of the stop was read from the system log.

| Round | Rounds | Sound closed within 30 ms of the change | Hung |
|---|---|---|---|
| A sound closes while an audio test activates the session | 60 | 41 | 0 |
| A sound closes while the test deactivates it | 98 | 51 | 0 |
| The outgoing sound closes at the hang-up of a call, 0 to 1.2 s after it connected | 50 | 7 | 0 |
| A sound closes at the hang-up of a room without other members | 43 | 31 | 0 |
| The test's streams close while a sound starts | 45 | | 0 |

In the three rounds whose log was read line by line and whose stop began inside the change, the stop
waited 131 to 188 ms, until the new device ran, and then returned. The code was left alone.

The rounds were repeated at `9ff3b1c7`, where the session changes on the device thread of MS-AUDIO-20:
36 each for a sound that closes at the activation, at the deactivation and as a room is left, for
streams that close while a sound starts, and for a sound that starts during the activation. None of the
180 hung. The sound that starts began 38 to 42 ms before the change or 46 to 60 ms after it. One round has
no reading.

**The abort of PR #212 is not explained.** That branch had neither the lock nor the fix of MS-AUDIO-09,
so it deactivated the session before the call's streams closed. A build with both as they were there
did not hang in 120 hang-ups. Starting a sound during the activation aborted that build in 12 of 14 runs, each time with
"Start:" and never with "Stop:".

## Candidates that are not findings

- **Trailing bytes after a SEA chunk are ignored** (Kimi A3). They change no decoded sample
  and no allocation, and the datagram size bounds them. Older versions accept them, so a
  refusal would only turn playable audio into loss.
- **audio-3** of the [2026-12-18 audit](../2026-12-18-network-race-audit/audio.md) was still
  marked suspected in its table. It is fixed.
  `player::tests::a_canceled_sound_ramps_down_from_its_last_frame_to_silence` reads the fade
  from the device for callbacks of 1, 7 and 480 frames.
- **A volume set right after `play` returns** can still apply to that sound, whose worker
  reads the volume when it starts.
- **Samples lost after resampling count at the device's rate.** The figure is only shown.

## Tests

MS-AUDIO-13 covers tests that passed while the code under them was broken.

- **SEA parser.** Its tests broke several rules in one frame, so a removed check went unnoticed.
  They now change one field of a valid frame, or cut it at every length.
- **SEA encoder.** Error bounds on single chunks cannot see drift. The layout and effort tests
  compare the state in each header with the decoder and pin the output.
- **cpal callbacks and the player.** Nothing ran them. The scripted device now drives fades,
  underruns, all ten sample formats, device loss, volume and device selection.
- **Jitter buffer, uplink, statistics and audio settings.** Most behavior had no unit test.
- **Codec bits of the input builder.** The test used the default value, which hid a lost setting.
- **Codec agreement.** No `media::` test covered how the two sides of a call settle on codec
  options. The new one checks that both reach the same.
- **Volume of a new peer.** A stream that started silent instead of at the output volume went
  unnoticed, and so did a reset of all peers that did nothing.
- **Rings.** The reader's last samples and a write that does not fit had no test. GLM found both
  by putting the old code back.
- **Datagrams, ringtones and errors.** Added the packet that holds only a sequence number, the
  ringtone of exactly the largest size, and the reason of a failed task.
- **End of a call.** No test noticed when `CallAudio::stop` returned before its workers had
  ended.
- **Mock host.** Nothing checked its signal, its pace or its rates.

## Lines that no test ran

The coverage run at `75c4b004` left these lines without a test. "After" comes from the tests of
both crates and the `media::` integration tests on `9dff6a97`. The commit after it covers one more
line of `player.rs`.

| File | Before | After | What runs now |
|---|---|---|---|
| `devices/cpal_host.rs` | 65 | 16 | A device that refuses its settings, a stream or the start, for all ten sample formats and both directions. Failed listings, no default device, an output error |
| `player.rs` | 56 | 34 | The same refusals for a sound, a backend that crashes, a runtime that ends during a sound, resampled sounds |
| `error.rs` | 41 | 9 | The text and the cause of each error that can occur here, in one table |
| `devices/error.rs` | 29 | 0 | The same table |
| `io/input.rs` | 15 | 2 | Fixed volume and threshold, a missing sink, codec settings that the encoder refuses |
| `io/output.rs` | 8 | 0 | Fixed volume, a missing source |
| core `media/audio.rs` | 8 | 0 | A CBR call as the peer hears it, each way an audio test can end, a failure that nobody reads |

The scripted device can now refuse each of these calls. The rest has no test for these reasons:

| Lines | Reason |
|---|---|
| `cpal_host.rs`, `player.rs` and `io/input.rs`: ring and iterator checks | Unreachable. The length was limited to what is there just before |
| `player.rs`: sample lengths and formats in `unpack_wav_frame` and `wav_to_sea`, and their two texts in `error.rs` | Unreachable. The header check accepts only the five formats, and only whole frames are unpacked |
| `player.rs`: errors of the resampler's buffers | Unreachable. The buffers are made for its largest block |
| `player.rs`: cancel between two checks of the blocking writer | A window of a few instructions. The next check, 50 ms later at most, finds the same |
| `cpal_host.rs`: three error logs and the debug text | They only print. The app always sets an error callback |
| `cpal_host.rs`: `Default` | Calls `new`. Only the CLI uses it |
| `error.rs`: `MissingWebAudioWrapper` | Only the web build returns it |

cargo-mutants cannot change match arms and struct fields like these, so 67 mutants of the files
above were made by hand. 65 are caught and one runs into the time limit. The last one leaves the
last chunk in the buffer that empties the resampler. It changes only input after the end of the
sound, and the fade-out covers what the filter carries over. Two others survived at first. The
closed stream in the blocking writer got a test, and the table of errors now checks that each
text shows its cause. After `31c62f54`, nine mutants of the length, the delay and the fades ran
again: eight are caught, and the last one is this survivor.

## Mutants

cargo-mutants 27.1.0 with nextest and without retries. "First" counts the survivors of the first
run that is still valid for a file, and "now" those at the end. A timeout means that the mutant
made a test wait or loop forever.

| File | Mutants | Caught | Survived first | Survive now | Timed out | Unviable |
|---|---|---|---|---|---|---|
| `adapters.rs` | 2 | 2 | 0 | 0 | 0 | 0 |
| `devices/cpal_host.rs` | 57 | 46 | 6 | 4 | 0 | 7 |
| `devices/direction.rs` | 1 | 1 | 0 | 0 | 0 | 0 |
| `devices/error.rs` | 3 | 2 | 0 | 0 | 0 | 1 |
| `devices/mock_host.rs` | 23 | 16 | 18 | 4 | 2 | 1 |
| `devices/mod.rs` | 2 | 1 | 0 | 0 | 0 | 1 |
| `error.rs` | 41 | 17 | 11 | 10 | 0 | 14 |
| `format.rs` | 4 | 4 | 0 | 0 | 0 | 0 |
| `internal/mod.rs` | 2 | 2 | 0 | 0 | 0 | 0 |
| `internal/processing.rs` | 27 | 27 | 0 | 0 | 0 | 0 |
| `internal/processor.rs` | 39 | 31 | 7 | 6 | 0 | 2 |
| `internal/state.rs` | 16 | 16 | 0 | 0 | 0 | 0 |
| `internal/thread.rs` | 14 | 2 | 4 | 4 | 0 | 8 |
| `internal/traits.rs` | 17 | 15 | 1 | 0 | 2 | 0 |
| `internal/utils.rs` | 88 | 68 | 0 | 0 | 0 | 20 |
| `io/input.rs` | 36 | 6 | 6 | 5 | 0 | 25 |
| `io/output.rs` | 18 | 0 | 0 | 0 | 0 | 18 |
| `io/traits.rs` | 2 | 2 | 1 | 0 | 0 | 0 |
| `player.rs` | 324 | 291 | 28 | 11 | 4 | 18 |
| `sea/codec/bits.rs` | 88 | 82 | 4 | 4 | 1 | 1 |
| `sea/codec/chunk.rs` | 139 | 111 | 25 | 25 | 0 | 3 |
| `sea/codec/common.rs` | 26 | 24 | 1 | 0 | 0 | 2 |
| `sea/codec/decoder.rs` | 24 | 21 | 2 | 2 | 0 | 1 |
| `sea/codec/dqt.rs` | 72 | 69 | 2 | 2 | 0 | 1 |
| `sea/codec/encoder_base.rs` | 84 | 75 | 8 | 2 | 0 | 7 |
| `sea/codec/encoder_cbr.rs` | 13 | 12 | 0 | 0 | 0 | 1 |
| `sea/codec/encoder_vbr.rs` | 171 | 152 | 24 | 13 | 5 | 1 |
| `sea/codec/encoder_vbr_beam.rs` | 163 | 145 | 16 | 7 | 4 | 7 |
| `sea/codec/file.rs` | 53 | 27 | 28 | 23 | 0 | 3 |
| `sea/codec/lms.rs` | 89 | 74 | 8 | 2 | 0 | 13 |
| `sea/codec/qt.rs` | 60 | 31 | 0 | 0 | 0 | 29 |
| `sea/decoder.rs` | 2 | 1 | 0 | 0 | 0 | 1 |
| `sea/encoder.rs` | 13 | 13 | 0 | 0 | 0 | 0 |
| core `media/audio.rs` | 45 | 11 | 12 | 12 | 0 | 22 |
| core `media/call_audio.rs` | 11 | 3 | 1 | 0 | 0 | 8 |
| core `media/connections.rs` | 78 | 60 | 9 | 8 | 2 | 8 |
| core `media/controls.rs` | 49 | 33 | 3 | 0 | 0 | 16 |
| core `media/mod.rs` | 6 | 5 | 3 | 0 | 0 | 1 |
| core `media/statistics.rs` | 30 | 16 | 0 | 0 | 6 | 8 |
| **All** | **1932** | **1514** | **228** | **144** | **26** | **248** |

- The other files of both areas have no mutants, apart from `platform/web_audio.rs` (see
  [Not covered](#not-covered)). The scripted test device is left out.
- The codec ran in a copy of the crate that holds only `sea/` and its tests.
- The core files ran against the `media::` tests. `audio.rs`, `call_audio.rs` and `mod.rs` also
  ran against the integration tests of that name, without those for video.
- Three mutants that the last run missed were caught by hand afterwards, two with a new test. They
  are `TaskError::source`, `CallAudio::stop` and the text of `SeaError`.
- Two runs of the core files were cut off by a signal from outside. 21 results of a time when two
  runs shared a copy were thrown away and repeated.

## Surviving mutants

The line numbers are those at `f7ed7aac`.

These reasons come from reading the code, except where a run is named.

| File | Mutants | Reason |
|---|---|---|
| `sea/codec/bits.rs` | `\|` to `^`, `reset_writer` removed | Equivalent. The bits do not overlap, and `finish_into` resets too |
| `sea/codec/chunk.rs` `serialize_into` | Size arithmetic | Equivalent. It only reserves capacity |
| `sea/codec/chunk.rs` `parse_into` | Boundaries of the length checks | Equivalent. A later section is then missing, and the frame is refused anyway |
| `sea/codec/file.rs` | `scratch_capacities`, lines 243 and 245 | Capacity, and the condition of an internal assertion |
| `sea/codec/decoder.rs` | Lines 38 and 39 | Unreachable. The output always has 480 samples |
| `sea/codec/dqt.rs` | Lines 85 and 107 | Equivalent. The step rounds down to the same value, and `take` stops at the end of the table |
| `sea/codec/encoder_base.rs` | Line 252 | Equivalent. It only ends a losing search early |
| `sea/codec/encoder_vbr.rs` | Lines 144, 147, 178, 180 and 207 | Equivalent. They change shares that are zero or a count that is discarded |
| `sea/codec/encoder_vbr.rs` | Line 234 | Unreachable in calls. A target of exactly one bit needs a setting below the 2 bits that peers accept |
| `sea/codec/encoder_vbr.rs` | Line 404 | Equivalent in quality. It picks the other of two scale factors with the same error |
| `sea/codec/encoder_vbr_beam.rs` | Lines 160, 279, 309 and 315 | Equivalent. The caller discards the result, the window covers both, or symbols are unique |
| `sea/codec/encoder_vbr_beam.rs` | Line 267, `len() - 2` to `len() / 2` | Equivalent. See below |
| `sea/codec/lms.rs` | Lines 25 and 49 | Equivalent. 4 - 2 is 4 / 2, and the sign is 1 or -1 |
| `sea/codec/common.rs` | Error text | Caught in the full crate. The codec's mutants ran in a copy without that test |
| `player.rs` | Lines 105, 524, 535, 562, 922, 925 and 927 | Equivalent. Wrapping, default values and boundaries where both sides agree |
| `player.rs` | Line 659 | Changes only the ring's size, which no test measures |
| `player.rs` | Line 700 | Announces the end of the fade early. The one-second wait after it hides that |
| `internal/processor.rs` | Lines 217, 220, 239 and 244 | Log output, and adding a loss of zero |
| `player.rs` | Line 1056 | wasm |
| `devices/cpal_host.rs` | Line 453 | Equivalent. The iterator ends the write, so a longer length changes nothing |
| `devices/cpal_host.rs` | Lines 490 and 519 | Equivalent. Both add the case of zero samples, which plays none |
| `devices/cpal_host.rs` | Line 58 | Debug output |
| `devices/mock_host.rs` | Line 111 | Equivalent for every buffer that is not empty |
| `internal/thread.rs`, `error.rs`, `io/input.rs` | wasm items | Not compiled on this platform |
| core `media/audio.rs` | web and iOS items | Not compiled on this platform |
| core `media/connections.rs` | Lines 133, 399, 402 and 416 | Log output |
| core `media/connections.rs` | Line 428 | Equivalent. It only reserves capacity |
| core `media/connections.rs` | Line 452 | Two sequence numbers exactly 2^31 apart, which have no order |

`encoder_vbr_beam.rs:267` decides when the search may look only at the four pairs around the
target instead of at all of them. The mutant takes the short way more often, but never when the
prediction is outside the `i16` range. For a prediction inside it, the four pairs always hold the
two nearest symbols if the magnitudes strictly rise. A clipped symbol lands on the sample's side
of the range limit, so it is never better than a nearer one. Two checks support this:

- All 4,080 rows of the codebook, for 1 to 8 scale factor bits and 1 to 8 residual bits, rise
  strictly.
- A model with 6-bit samples compared both searches for 1,500 random rows and every prediction
  and sample, 2,868,736 cases. The mutant differed 10,462 times, only in rows that repeat a
  magnitude.

## Stress, fuzzing and sanitizers

| Run | Duration | Result |
|---|---|---|
| Fuzz `encode`, first run | - | Found MS-AUDIO-04 |
| Fuzz `encode`, after the fix | 601 s | 11,977 inputs, clean |
| Fuzz `sea_frame` | 601 s | 1,809,382 inputs, clean |
| Fuzz `sea_file` | 601 s | 855,434 inputs, clean |
| Fuzz `wav` | 601 s | 243,565 inputs, clean |
| Fuzz `wav`, with extensible formats | 301 s | 92,492 inputs, clean |
| Random encoder layouts and signals | 300 s | 32,149 streams of 20 chunks, no drift |
| `media::` unit tests in core, 50 times, at `f7ed7aac` | 121 s | All passed |
| `cpal_host`, `player` and `internal::traits`, 50 times | 196 s | All passed |
| `media::` and `room::lifecycle` integration tests, 10 times | 703 s | All passed |
| `media::` integration tests, 10 times, at `f7ed7aac` | 223 s | All passed |
| `packets_that_are_not_played_count_as_lost_once`, 20 times | 51 s | All passed |
| Main suite at `f7ed7aac` | 27 s | 532 of 532 |
| Core integration suite at `f7ed7aac` | 171 s | 349 of 349 |
| AddressSanitizer, audio crate | - | 195 of 195 |
| ThreadSanitizer with a rebuilt `std`, audio crate | - | 197 of 197 |

The checks after the work on the [lines that no test ran](#lines-that-no-test-ran), without retries:

| Run | Duration | Result |
|---|---|---|
| `cargo fmt`, Clippy for both packages with all targets and features | - | No new warning |
| Main suite | 25 s | 699 of 699, 2 skipped |
| Core integration suite | 189 s | 408 of 408 |
| New tests, `--stress-count 10`, in the audio crate, the core and its integration suite | 48 s | 10 of 10 rounds each |

After `31c62f54`, also without retries: `cargo fmt` and Clippy as above, the main suite with 699 of 699
and 2 skipped, the `media::` integration tests with 61 of 61, and 10 of 10 stress rounds of the 53
player tests and the 2 ALSA sound tests.

The checks after MS-AUDIO-20, at `6d33f23c`, without retries:

| Run | Duration | Result |
|---|---|---|
| `cargo fmt`, Clippy for the three packages with all targets and features | - | No warning in the core and the CLI. The audio crate did not change |
| Main suite | 33 s | 776 of 776, 2 skipped |
| Core integration suite | 208 s | 449 of 449 |
| The 75 new and changed tests of the core and the CLI, `--stress-count 10` | 187 s | 10 of 10 rounds |
| `call::`, `room::` and `media::` integration tests, `--stress-count 10` | 1,508 s | 10 of 10 rounds of 331 tests |
| `cargo check` for `wasm32-unknown-unknown`, and for Android `arm64-v8a` with cargo-ndk | - | Both pass |
| Flutter Rust Bridge codegen | - | No difference |

The checks after the review of MS-AUDIO-20, at `f87f5aee`, without retries:

| Run | Duration | Result |
|---|---|---|
| `cargo fmt`, Clippy for the three packages with all targets and features | - | No warning in the core and the CLI. The audio crate did not change |
| Main suite | 32 s | 786 of 786, 2 skipped |
| Core integration suite | 209 s | 459 of 459 |
| The 130 tests of the changed modules in the core and the CLI, `--stress-count 10` | 195 s | 10 of 10 rounds |
| `call::`, `room::`, `media::` and `session::` integration tests, `--stress-count 10` | 1,925 s | 3,939 of 3,940, see below |
| `cargo check` for `wasm32-unknown-unknown`, and for Android `arm64-v8a` with cargo-ndk | - | Both pass |
| Flutter Rust Bridge codegen | - | No difference |

The first run of the integration suite failed three tests that relied on the old order, which
the review above lists. The bridge codegen then stopped with "unexpected token", because the call
controller used `std::pin::pin!`, which expands to `super let`, and the codegen reads the expanded
crate. Every other use of that macro is in a test. The controller uses `tokio::pin!`. The table
is the run after both corrections.

The one failure of the last row was `a_second_restart_repeats_a_hang_up_of_the_second_iteration`
in the second round. After the second restart of the manager, the scripted peer's new connection
did not come up within its fifteen seconds. The manager logged `incoming_handshake_timed_out` for
one attempt and "authentication failed" for two more. No session existed yet, and none of the
code that changed runs there. The test then passed 60 of 60 times alone, and the same row passed
10 of 10 rounds one commit earlier, before the change of the pin macro. The cause is
MS-ROOMS-29.

The checks after KIMI-A20-03, at `e62a290d`, without retries:

| Run | Duration | Result |
|---|---|---|
| `cargo fmt`, Clippy for the core with all targets and features | - | No warning |
| Main suite | 33 s | 787 of 787, 2 skipped |
| Core integration suite | 210 s | 460 of 460 |
| Unit tests of `room`, `session`, `call` and `media` in the core, `--stress-count 10` | 29 s | 10 of 10 rounds of 198 tests |
| `call::`, `room::`, `media::` and `session::` integration tests, `--stress-count 10` | 1,923 s | 10 of 10 rounds of 395 tests |

An earlier 50-times run failed seven times on a new test that assumed a volume change right
after `play` could not reach that sound. The test was wrong and was corrected.

Encode time per frame, the lowest of 200 alternating rounds on one core at a load of 8, by a
separate program that links both versions.

| Encoder at 5 bits | `a485f97b` | With the fixes |
|---|---|---|
| CBR | 16.2 us | 16.0 us |
| VBR, effort 0 | 26.4 us | 26.3 us |
| VBR, effort 2 | 127.6 us | 127.1 us |
| VBR, effort 6 | 238.7 us | 235.7 us |

The repository's throughput benchmark (`throughput_bench`), `a485f97b` against `c04f7026`, whose
production code is the same as at the end. The values are medians of 15 short runs. The three
series ran in turns, in random order, on four cores at a load of 12 to 20, and the base ran twice
to show the noise.

| Benchmark | Base | Base again | With the fixes | Against the mean of both |
|---|---|---|---|---|
| Input, pure | 6.42 ms | 6.40 ms | 6.32 ms | -1.4% |
| Input, encode | 15.42 ms | 15.28 ms | 15.36 ms | +0.1% |
| Input, resample | 8.90 ms | 9.06 ms | 9.11 ms | +1.5% |
| Input, denoise | 27.89 ms | 27.81 ms | 27.61 ms | -0.9% |
| Input, denoise+encode | 37.16 ms | 36.91 ms | 37.12 ms | +0.2% |
| Input, resample+denoise | 28.79 ms | 29.38 ms | 28.98 ms | -0.4% |
| Input, resample+denoise+encode | 38.99 ms | 38.48 ms | 38.63 ms | -0.3% |
| Output, pure | 0.39 ms | 0.40 ms | 0.42 ms | +6.9% |
| Output, resample | 3.17 ms | 3.05 ms | 3.23 ms | +3.8% |
| Output, codec | 4.15 ms | 4.03 ms | 3.97 ms | -3.1% |
| Output, codec_resample | 6.46 ms | 6.63 ms | 6.67 ms | +1.9% |

The two series of the base differ by up to 4%. The largest difference, 0.03 ms for 1,000 frames
on the bare output path, is in code that has not changed. Four full runs of the benchmark before that could not
be used to compare the versions, because the load rose from 13 to 31 between them.

## Not covered

- Miri is not installed for the nightly toolchain here.
- Nothing ran on Windows or in a browser. The wasm build was only type-checked.
- `platform/web_audio.rs` was read but not mutated, because it compiles only for wasm.
- The speakers and the microphone of a Mac are the only physical sound devices that were used. The iOS
  Simulator plays through them too.
- No iPhone was used. In the Simulator a call went on for 47 s behind another app. `Info.plist` does
  not list `audio` as a background mode, so an iPhone may suspend the app there.
- The device thread of MS-AUDIO-20 ran on macOS and in the iOS Simulator, and not on an iPhone or on
  Windows.
- The test for an audio thread that cannot start runs on Linux alone.
- No generated mutant of `io/output.rs` compiles, so only its tests speak for it.
- The order of the two reads in `RingBufferInput::read_into` has no test. The window between them
  is a few instructions.
