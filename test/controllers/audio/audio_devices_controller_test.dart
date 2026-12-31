import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/controllers/audio/audio_devices_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/logging/console.dart';

typedef _Devices = (List<AudioDevice>, List<AudioDevice>);

const AudioDevice _yeti =
    AudioDevice(name: 'Blue Yeti Stereo Microphone', id: 'alsa_input.usb-yeti');
const AudioDevice _headset =
    AudioDevice(name: 'Jabra Evolve2 65 Headset', id: 'bluez_output.jabra');

/// Answers each request for the devices with the next scripted answer, which
/// is a device list, a future of one, or an error to throw.
class _ScriptedDevices implements Telepathy {
  final List<Object> answers = <Object>[];
  int calls = 0;

  @override
  Future<_Devices> listDevices() async {
    calls += 1;
    final Object answer = answers.isEmpty
        ? (const <AudioDevice>[], const <AudioDevice>[])
        : answers.removeAt(0);
    if (answer is _Devices) return answer;
    if (answer is Future<_Devices>) return answer;
    throw answer;
  }

  @override
  Object? noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

bool _failureLogged() => console.logs
    .any((Log log) => log.message.contains('Failed to update audio devices'));

void main() {
  late _ScriptedDevices telepathy;

  setUp(() {
    console.logs.clear();
    telepathy = _ScriptedDevices();
  });

  test('the lists start with Default and take the devices of the backend',
      () async {
    telepathy.answers.add((<AudioDevice>[_yeti], <AudioDevice>[_headset]));
    final AudioDevices devices = AudioDevices(telepathy: telepathy);
    addTearDown(devices.dispose);
    int notifications = 0;
    devices.addListener(() => notifications++);

    expect(devices.hasLoadedDevices, isFalse);
    expect(devices.inputDevices, const <AudioDevice>[
      AudioDevice(name: 'Default', id: ''),
    ]);

    await pumpEventQueue();

    expect(devices.hasLoadedDevices, isTrue);
    expect(devices.inputDevices, const <AudioDevice>[
      AudioDevice(name: 'Default', id: ''),
      _yeti,
    ]);
    expect(devices.outputDevices, const <AudioDevice>[
      AudioDevice(name: 'Default', id: ''),
      _headset,
    ]);
    expect(notifications, 1);
  });

  test('only a list that changed notifies', () async {
    telepathy.answers.addAll(<Object>[
      (<AudioDevice>[_yeti], <AudioDevice>[]),
      (<AudioDevice>[_yeti], <AudioDevice>[]),
      (<AudioDevice>[_yeti], <AudioDevice>[_headset]),
      (<AudioDevice>[], <AudioDevice>[_headset]),
    ]);
    final AudioDevices devices = AudioDevices(telepathy: telepathy);
    addTearDown(devices.dispose);
    await pumpEventQueue();
    int notifications = 0;
    devices.addListener(() => notifications++);

    await devices.updateDevices();
    expect(notifications, 0, reason: 'the same devices');

    await devices.updateDevices();
    expect(notifications, 1, reason: 'an output device appeared');
    expect(devices.outputDevices.last, _headset);

    await devices.updateDevices();
    expect(notifications, 2, reason: 'the input device left');
    expect(devices.inputDevices, hasLength(1));
  });

  test('an empty first answer still counts as loaded', () async {
    final AudioDevices devices = AudioDevices(telepathy: telepathy);
    addTearDown(devices.dispose);
    int notifications = 0;
    devices.addListener(() => notifications++);

    await pumpEventQueue();

    expect(devices.hasLoadedDevices, isTrue);
    expect(notifications, 1);
  });

  test('a refresh waits for the one in flight, and a failed one is retried',
      () async {
    final Completer<_Devices> slow = Completer<_Devices>();
    telepathy.answers
      ..add(slow.future)
      ..add(StateError('the audio host went away'))
      ..add((<AudioDevice>[_yeti], <AudioDevice>[]));
    final AudioDevices devices = AudioDevices(telepathy: telepathy);
    addTearDown(devices.dispose);

    await devices.updateDevices();
    expect(telepathy.calls, 1, reason: 'the first refresh is still out');

    slow.complete((<AudioDevice>[], <AudioDevice>[]));
    await pumpEventQueue();
    await devices.updateDevices();
    expect(telepathy.calls, 2);
    expect(_failureLogged(), isTrue);
    expect(devices.inputDevices, hasLength(1));

    await devices.updateDevices();
    expect(telepathy.calls, 3, reason: 'a failure does not block the next one');
    expect(devices.inputDevices.last, _yeti);
  });

  test('a device list that arrives after disposal changes nothing', () async {
    final Completer<_Devices> slow = Completer<_Devices>();
    telepathy.answers.add(slow.future);
    final AudioDevices devices = AudioDevices(telepathy: telepathy);
    devices.dispose();

    slow.complete((<AudioDevice>[_yeti], <AudioDevice>[_headset]));
    await pumpEventQueue();

    expect(devices.hasLoadedDevices, isFalse);
    expect(devices.inputDevices, hasLength(1));
    expect(_failureLogged(), isFalse);
  });

  testWidgets('updates run twice a second until they are paused',
      (WidgetTester tester) async {
    final AudioDevices devices = AudioDevices(telepathy: telepathy);
    await tester.pump();
    expect(telepathy.calls, 1);

    devices.startUpdates();
    await tester.pump(const Duration(milliseconds: 1250));
    expect(telepathy.calls, 3);

    // Starting again replaces the timer instead of adding one.
    devices.startUpdates();
    await tester.pump(const Duration(milliseconds: 1000));
    expect(telepathy.calls, 5);

    devices.pauseUpdates();
    await tester.pump(const Duration(seconds: 5));
    expect(telepathy.calls, 5);

    devices.startUpdates();
    devices.dispose();
    await tester.pump(const Duration(seconds: 5));
    expect(telepathy.calls, 5, reason: 'disposal stops the updates');
  });
}
