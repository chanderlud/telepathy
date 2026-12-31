import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/audio/audio_settings_controller.dart';
import 'package:telepathy/core/rust/lib.dart';

import '../../support/preferences/parked_preferences.dart';

const _usbMic = AudioDevice(
  name: 'Yeti Stereo Microphone — Blue',
  id: 'alsa:hw:CARD=Microphones,DEV=0',
);
const _dac = AudioDevice(
  name: 'Schiit Modi+ (USB DAC)',
  id: 'coreaudio:AppleUSBAudioEngine:Schiit Audio:Modi+:1',
);
const _default = AudioDevice(name: 'Default', id: '');

void main() {
  setUp(() {
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });

  tearDown(() {
    SharedPreferencesAsyncPlatform.instance = null;
  });

  Future<AudioSettingsController> load() async {
    final controller =
        AudioSettingsController(options: SharedPreferencesAsync());
    await controller.init();
    return controller;
  }

  test('changes are saved one at a time, so the newest is the one that stays',
      () async {
    final ParkedPreferences store = ParkedPreferences();
    SharedPreferencesAsyncPlatform.instance = store;
    final controller = await load();
    store.parking = true;

    final List<String> saved = <String>[];
    Future<void> change(String what, Future<void> update) =>
        update.then((_) => saved.add(what));
    final List<Future<void>> changes = <Future<void>>[
      change('volume 3', controller.updateOutputVolume(3)),
      change('volume 9', controller.updateOutputVolume(9)),
      change('input volume', controller.updateInputVolume(-2)),
      change('sound volume', controller.updateSoundVolume(4)),
      change('sensitivity', controller.updateInputSensitivity(20)),
      change('denoise', controller.updateUseDenoise(false)),
      change('model', controller.setDenoiseModel('Hogwash')),
      change('input', controller.updateInputDevice(_usbMic.id, name: 'Yeti')),
      change('output', controller.updateOutputDevice(_dac.id, name: 'Modi')),
      change(
          'names',
          controller.rememberDeviceNames(
            inputDevices: const [_default, _usbMic],
            outputDevices: const [_default, _dac],
          )),
      change('volume 5', controller.updateOutputVolume(5)),
    ];
    await pumpEventQueue();
    expect(controller.outputVolume, 5, reason: 'in use at once');
    expect(store.waiting, <String>['outputVolume'],
        reason: 'a store may finish two writes in either order');
    expect(saved, isEmpty, reason: 'a change is done once it is on the disk');

    // Each write comes up only when the one before it is through.
    final List<String> order = <String>[];
    while (store.waiting.isNotEmpty) {
      order.add(store.waiting.single);
      store.finish(store.waiting.single);
      await pumpEventQueue();
    }
    await Future.wait(changes);
    expect(order, <String>[
      'outputVolume',
      'outputVolume',
      'inputVolume',
      'soundVolume',
      'inputSensitivity',
      'useDenoise',
      'denoiseModel',
      'inputDeviceId',
      'inputDeviceName',
      'outputDeviceId',
      'outputDeviceName',
      'inputDeviceName',
      'outputDeviceName',
      'outputVolume',
    ]);
    expect(saved, <String>[
      'volume 3',
      'volume 9',
      'input volume',
      'sound volume',
      'sensitivity',
      'denoise',
      'model',
      'input',
      'output',
      'names',
      'volume 5',
    ]);

    store.parking = false;
    final reloaded = await load();
    expect(reloaded.outputVolume, 5);
    expect(reloaded.inputDeviceId, _usbMic.id);
    expect(reloaded.inputDeviceName, _usbMic.name);
    expect(reloaded.outputDeviceName, _dac.name);
  });

  test('nothing stored means the defaults, and loading announces them',
      () async {
    final controller =
        AudioSettingsController(options: SharedPreferencesAsync());
    var notifications = 0;
    controller.addListener(() => notifications++);

    await controller.init();

    expect(controller.outputVolume, 0);
    expect(controller.inputVolume, 0);
    expect(controller.soundVolume, -10);
    expect(controller.inputSensitivity, -16);
    expect(controller.useDenoise, isTrue);
    expect(controller.denoiseModel, 'Vanilla');
    expect(controller.outputDeviceId, isNull);
    expect(controller.inputDeviceId, isNull);
    expect(notifications, 1);
  });

  test('a new device name that starts early is not replaced by the older one',
      () async {
    final ParkedPreferences store = ParkedPreferences();
    SharedPreferencesAsyncPlatform.instance = store;
    final controller = await load();
    store.parking = true;
    unawaited(controller.updateInputDevice('usb-1', name: 'Mikrofon'));
    unawaited(controller.rememberDeviceNames(
      inputDevices: const <AudioDevice>[
        AudioDevice(id: 'usb-1', name: 'Mikrofon (Büro)'),
      ],
      outputDevices: const <AudioDevice>[],
    ));
    await pumpEventQueue();

    controller.saveNow();
    // A phone carries the writes out in the order it got them.
    while (store.waiting.isNotEmpty) {
      store.finish(store.waiting.first);
      await pumpEventQueue();
    }

    await controller.settled();
    store.parking = false;
    final SharedPreferencesAsync options = SharedPreferencesAsync();
    expect(await options.getString('inputDeviceId'), 'usb-1');
    expect(await options.getString('inputDeviceName'), 'Mikrofon (Büro)');
  });

  test('stored numbers no slider can reach are brought within its limits',
      () async {
    final SharedPreferencesAsync options = SharedPreferencesAsync();
    for (final (double stored, (double, double, double, double) expected)
        in <(double, (double, double, double, double))>[
      (100, (15, 15, 20, 50)),
      (double.infinity, (15, 15, 20, 50)),
      (-100, (-15, -15, -20, -16)),
      (double.negativeInfinity, (-15, -15, -20, -16)),
      (double.nan, (0, 0, -10, -16)),
      (7.5, (7.5, 7.5, 7.5, 7.5)),
    ]) {
      for (final String key in <String>[
        'outputVolume',
        'inputVolume',
        'soundVolume',
        'inputSensitivity',
      ]) {
        await options.setDouble(key, stored);
      }

      final controller = await load();

      expect((
        controller.outputVolume,
        controller.inputVolume,
        controller.soundVolume,
        controller.inputSensitivity,
      ), expected, reason: '$stored');
    }
  });

  test('a changed setting is announced, in use, and there after a restart',
      () async {
    final controller = await load();
    var notifications = 0;
    controller.addListener(() => notifications++);

    /// Makes one change and returns the controller of the next start.
    Future<AudioSettingsController> change(
        Future<void> Function() update) async {
      final int before = notifications;
      await update();
      expect(notifications, before + 1);
      return load();
    }

    expect(
        (await change(() => controller.updateOutputVolume(7.5))).outputVolume,
        7.5);
    expect(controller.outputVolume, 7.5);
    expect(
        (await change(() => controller.updateInputVolume(-3.25))).inputVolume,
        -3.25);
    expect(controller.inputVolume, -3.25);
    expect(
        (await change(() => controller.updateSoundVolume(12))).soundVolume, 12);
    expect(controller.soundVolume, 12);
    expect(
        (await change(() => controller.updateInputSensitivity(31.5)))
            .inputSensitivity,
        31.5);
    expect(controller.inputSensitivity, 31.5);
    expect((await change(() => controller.updateUseDenoise(false))).useDenoise,
        isFalse);
    expect(controller.useDenoise, isFalse);
    expect(
        (await change(() => controller.setDenoiseModel('Hogwash')))
            .denoiseModel,
        'Hogwash');
    expect(controller.denoiseModel, 'Hogwash');

    final AudioSettingsController cleared =
        await change(() => controller.setDenoiseModel(null));
    expect(controller.denoiseModel, isNull);
    expect(cleared.denoiseModel, 'Vanilla',
        reason: 'no stored model is the built-in one at the next start');
  });

  test('a selected device is announced once, with its id and name', () async {
    final controller = await load();
    var notifications = 0;
    controller.addListener(() => notifications++);

    await controller.updateInputDevice(_usbMic.id, name: _usbMic.name);
    expect(notifications, 1);
    expect(controller.inputDeviceId, _usbMic.id);
    expect(controller.inputDeviceName, _usbMic.name);
    expect((await load()).inputDeviceId, _usbMic.id);

    await controller.updateOutputDevice(_dac.id, name: _dac.name);
    expect(notifications, 2);
    expect(controller.outputDeviceId, _dac.id);
    expect((await load()).outputDeviceId, _dac.id);

    await controller.updateInputDevice(null);
    expect(controller.inputDeviceName, isNull);
    expect((await load()).inputDeviceId, isNull);
    expect((await load()).inputDeviceName, isNull);
  });

  test('an output device that was renamed gets its new name, and only that',
      () async {
    final controller = await load();
    await controller.updateOutputDevice(_dac.id, name: 'Modi (old name)');
    await controller.updateInputDevice(_usbMic.id, name: _usbMic.name);
    var notifications = 0;
    controller.addListener(() => notifications++);

    await controller.rememberDeviceNames(
      inputDevices: const [_default, _usbMic],
      outputDevices: const [_default, _dac],
    );

    expect(notifications, 1);
    expect(controller.outputDeviceName, _dac.name);
    expect(controller.inputDeviceName, _usbMic.name);
    final reloaded = await load();
    expect(reloaded.outputDeviceName, _dac.name);
    expect(reloaded.inputDeviceName, _usbMic.name);
  });

  test('a device that is missing keeps its name when the other one is renamed',
      () async {
    final controller = await load();
    await controller.updateInputDevice(_usbMic.id, name: 'Yeti Stereo');
    await controller.updateOutputDevice(_dac.id, name: 'Modi (old name)');

    // The microphone is unplugged, and the DAC shows up under a new name.
    await controller.rememberDeviceNames(
      inputDevices: const [_default],
      outputDevices: const [_default, _dac],
    );
    expect(controller.inputDeviceName, 'Yeti Stereo');
    expect(controller.outputDeviceName, _dac.name);

    await controller.rememberDeviceNames(
      inputDevices: const [_default, _usbMic],
      outputDevices: const [_default],
    );
    expect(controller.inputDeviceName, _usbMic.name);
    expect(controller.outputDeviceName, _dac.name);
    final reloaded = await load();
    expect(reloaded.inputDeviceName, _usbMic.name);
    expect(reloaded.outputDeviceName, _dac.name);
  });

  test('selecting a device stores its name, and Default clears it', () async {
    final controller = await load();

    await controller.updateOutputDevice(_dac.id, name: _dac.name);
    await controller.updateInputDevice(_usbMic.id, name: _usbMic.name);
    var reloaded = await load();
    expect(reloaded.outputDeviceName, _dac.name);
    expect(reloaded.inputDeviceName, _usbMic.name);

    await controller.updateOutputDevice(null, name: 'Default');
    reloaded = await load();
    expect(reloaded.outputDeviceId, isNull);
    expect(reloaded.outputDeviceName, isNull);
    expect(reloaded.inputDeviceName, _usbMic.name);
  });

  test('a device list fills in the name of a selection saved without one',
      () async {
    await SharedPreferencesAsync().setString('inputDeviceId', _usbMic.id);
    final controller = await load();
    expect(controller.inputDeviceName, isNull);
    var notifications = 0;
    controller.addListener(() => notifications++);

    await controller.rememberDeviceNames(
      inputDevices: const [_default, _usbMic],
      outputDevices: const [_default, _dac],
    );
    expect(controller.inputDeviceName, _usbMic.name);
    expect(controller.outputDeviceName, isNull,
        reason: 'Default output is selected, so there is no name to keep');
    expect(notifications, 1);
    expect((await load()).inputDeviceName, _usbMic.name);

    // An unchanged list does not notify again.
    await controller.rememberDeviceNames(
      inputDevices: const [_default, _usbMic],
      outputDevices: const [_default, _dac],
    );
    expect(notifications, 1);
  });

  test('the last known name is kept while the device is missing', () async {
    final controller = await load();
    await controller.updateInputDevice(_usbMic.id, name: 'Yeti Stereo');

    await controller.rememberDeviceNames(
      inputDevices: const [_default],
      outputDevices: const [_default],
    );
    expect(controller.inputDeviceName, 'Yeti Stereo');

    // A renamed device updates the stored name when it is seen again.
    await controller.rememberDeviceNames(
      inputDevices: const [_default, _usbMic],
      outputDevices: const [_default],
    );
    expect((await load()).inputDeviceName, _usbMic.name);
  });
}
