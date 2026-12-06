import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/core/rust/lib.dart';

class AudioSettingsController with ChangeNotifier {
  final SharedPreferencesAsync options;

  /// the output volume for calls (applies to output device)
  late double outputVolume;

  /// the input volume for calls (applies to input device)
  late double inputVolume;

  /// the output volume for sound effects
  late double soundVolume;

  /// the input sensitivity for calls
  late double inputSensitivity;

  /// whether to use rnnoise
  late bool useDenoise;

  /// the name of a denoise model
  late String? denoiseModel;

  /// the output device for calls
  late String? outputDeviceId;

  /// the input device for calls
  late String? inputDeviceId;

  String? _outputDeviceName;
  String? _inputDeviceName;

  /// The last known name of [outputDeviceId], kept so the settings can name
  /// the device while it is disconnected.
  String? get outputDeviceName => _outputDeviceName;

  /// The last known name of [inputDeviceId].
  String? get inputDeviceName => _inputDeviceName;

  AudioSettingsController({required this.options});

  Future<void> init() async {
    outputVolume = await options.getDouble('outputVolume') ?? 0;
    inputVolume = await options.getDouble('inputVolume') ?? 0;
    soundVolume = await options.getDouble('soundVolume') ?? -10;
    inputSensitivity = await options.getDouble('inputSensitivity') ?? -16;
    useDenoise = await options.getBool('useDenoise') ?? true;
    denoiseModel = await options.getString('denoiseModel') ?? 'Vanilla';
    outputDeviceId = await options.getString('outputDeviceId');
    inputDeviceId = await options.getString('inputDeviceId');
    _outputDeviceName = await options.getString('outputDeviceName');
    _inputDeviceName = await options.getString('inputDeviceName');

    notifyListeners();
  }

  Future<void> updateOutputVolume(double volume) async {
    outputVolume = volume;
    await options.setDouble('outputVolume', volume);
    notifyListeners();
  }

  Future<void> updateInputVolume(double volume) async {
    inputVolume = volume;
    await options.setDouble('inputVolume', volume);
    notifyListeners();
  }

  Future<void> updateSoundVolume(double volume) async {
    soundVolume = volume;
    await options.setDouble('soundVolume', volume);
    notifyListeners();
  }

  Future<void> updateInputSensitivity(double sensitivity) async {
    inputSensitivity = sensitivity;
    await options.setDouble('inputSensitivity', sensitivity);
    notifyListeners();
  }

  Future<void> updateUseDenoise(bool use) async {
    useDenoise = use;
    await options.setBool('useDenoise', use);
    notifyListeners();
  }

  Future<void> setDenoiseModel(String? model) async {
    denoiseModel = model;

    if (model != null) {
      await options.setString('denoiseModel', model);
    } else {
      await options.remove('denoiseModel');
    }

    notifyListeners();
  }

  /// Selects the output device; null [deviceId] means the system default.
  Future<void> updateOutputDevice(String? deviceId, {String? name}) async {
    outputDeviceId = deviceId;
    _outputDeviceName = deviceId == null ? null : name;
    await _setOptionalString('outputDeviceId', deviceId);
    await _setOptionalString('outputDeviceName', _outputDeviceName);

    notifyListeners();
  }

  /// Selects the input device; null [deviceId] means the system default.
  Future<void> updateInputDevice(String? deviceId, {String? name}) async {
    inputDeviceId = deviceId;
    _inputDeviceName = deviceId == null ? null : name;
    await _setOptionalString('inputDeviceId', deviceId);
    await _setOptionalString('inputDeviceName', _inputDeviceName);

    notifyListeners();
  }

  /// Records the current names of the selected devices from a device list,
  /// so a selection saved before names were stored, or a renamed device,
  /// still shows the right name after the device disconnects.
  Future<void> rememberDeviceNames({
    required List<AudioDevice> inputDevices,
    required List<AudioDevice> outputDevices,
  }) async {
    final String? inputName = _nameOf(inputDeviceId, inputDevices);
    final String? outputName = _nameOf(outputDeviceId, outputDevices);
    final bool inputChanged =
        inputName != null && inputName != _inputDeviceName;
    final bool outputChanged =
        outputName != null && outputName != _outputDeviceName;
    if (!inputChanged && !outputChanged) return;

    if (inputChanged) _inputDeviceName = inputName;
    if (outputChanged) _outputDeviceName = outputName;
    notifyListeners();
    if (inputChanged) await options.setString('inputDeviceName', inputName);
    if (outputChanged) await options.setString('outputDeviceName', outputName);
  }

  static String? _nameOf(String? deviceId, List<AudioDevice> devices) {
    if (deviceId == null || deviceId.isEmpty) return null;
    for (final AudioDevice device in devices) {
      if (device.id == deviceId) return device.name;
    }
    return null;
  }

  Future<void> _setOptionalString(String key, String? value) {
    return value == null ? options.remove(key) : options.setString(key, value);
  }
}
