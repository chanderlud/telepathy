import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/audio_settings_controller.dart';
import 'package:telepathy/core/rust/lib.dart';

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
