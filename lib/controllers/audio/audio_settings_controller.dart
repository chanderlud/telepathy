import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/core/constants/audio_constants.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/files/asset_loader.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/logging/frontend_errors.dart';
import 'package:telepathy/controllers/turn_queue.dart';

enum AudioDeviceDirection { input, output }

class AudioSettingsController with ChangeNotifier {
  final SharedPreferencesAsync options;

  /// the output volume for calls (applies to output device)
  late double outputVolume;

  /// the input volume for calls (applies to input device)
  late double inputVolume;

  /// the output volume for sound effects
  late double soundVolume;

  late double inputSensitivity;

  late bool useDenoise;

  late String? denoiseModel;

  late String? outputDeviceId;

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
    outputVolume = withinLimits(await options.getDouble('outputVolume') ?? 0,
        minCallVolume, maxCallVolume,
        ifNaN: 0);
    inputVolume = withinLimits(await options.getDouble('inputVolume') ?? 0,
        minCallVolume, maxCallVolume,
        ifNaN: 0);
    soundVolume = withinLimits(await options.getDouble('soundVolume') ?? -10,
        minSoundVolume, maxSoundVolume,
        ifNaN: -10);
    inputSensitivity = withinLimits(
        await options.getDouble('inputSensitivity') ?? -16,
        minInputSensitivity,
        maxInputSensitivity,
        ifNaN: -16);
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
    notifyListeners();
    await _save(() => options.setDouble('outputVolume', volume));
  }

  Future<void> updateInputVolume(double volume) async {
    inputVolume = volume;
    notifyListeners();
    await _save(() => options.setDouble('inputVolume', volume));
  }

  Future<void> updateSoundVolume(double volume) async {
    soundVolume = volume;
    notifyListeners();
    await _save(() => options.setDouble('soundVolume', volume));
  }

  Future<void> updateInputSensitivity(double sensitivity) async {
    inputSensitivity = sensitivity;
    notifyListeners();
    await _save(() => options.setDouble('inputSensitivity', sensitivity));
  }

  Future<void> updateUseDenoise(bool use) async {
    useDenoise = use;
    notifyListeners();
    await _save(() => options.setBool('useDenoise', use));
  }

  bool get changingNoiseSuppression => _changingNoiseSuppression;
  bool _changingNoiseSuppression = false;

  Future<void> selectNoiseSuppression(
      String? model, Telepathy telepathy) async {
    if (_changingNoiseSuppression) return;
    _changingNoiseSuppression = true;
    notifyListeners();
    try {
      if (model != null) {
        if (model == _denoiseModelInUse && model == denoiseModel) {
          unawaited(setDenoiseModel(model));
        } else {
          await selectDenoiseModel(model, telepathy);
        }
      }
      final bool enabled = model != null;
      telepathy.setDenoise(denoise: enabled);
      unawaited(updateUseDenoise(enabled));
    } finally {
      _changingNoiseSuppression = false;
      notifyListeners();
    }
  }

  Future<void> setDenoiseModel(String? model) async {
    denoiseModel = model;
    notifyListeners();
    await _save(() => _setOptionalString('denoiseModel', model));
  }

  /// The model the backend took over last. It starts with the built-in one.
  String? _denoiseModelInUse = 'Vanilla';

  /// Whether [restoreDenoiseModel] had to leave the stored model out.
  bool denoiseModelRefused = false;

  int _modelChoices = 0;

  /// The backend parses a model before it takes it over, so two calls at once
  /// can end in either order.
  final TurnQueue _modelChanges = TurnQueue();

  /// Hands [model] to [telepathy], where null and Vanilla are the built-in one.
  /// A model that is no longer the last choice is dropped, whatever became of
  /// it.
  Future<void> _applyDenoiseModel(String? model, Telepathy telepathy) async {
    final int choice = ++_modelChoices;
    try {
      Uint8List? bytes;
      if (model != null && model != 'Vanilla') {
        bytes = await readAssetBytes('models/$model.rnn');
      }
      await _modelChanges.add(() async {
        if (choice != _modelChoices) return;
        await telepathy.setModel(model: bytes);
        _denoiseModelInUse = model;
      });
    } catch (_) {
      if (choice == _modelChoices) rethrow;
    }
  }

  /// Selects [model] and hands it to [telepathy]. On an error the model in use
  /// is selected again, unless another one was chosen meanwhile.
  Future<void> selectDenoiseModel(String model, Telepathy telepathy) async {
    final Future<void> applied = _applyDenoiseModel(model, telepathy);
    final int choice = _modelChoices;
    try {
      await applied;
    } catch (_) {
      // An earlier model can still be on its way to the backend.
      await _modelChanges.settled;
      if (choice != _modelChoices) return;
      unawaited(setDenoiseModel(_denoiseModelInUse));
      rethrow;
    }
    if (choice == _modelChoices) unawaited(setDenoiseModel(model));
  }

  /// Hands the stored model to [telepathy]. One that cannot be used stays stored
  /// for the next start, and [denoiseModel] names the one in use.
  Future<void> restoreDenoiseModel(Telepathy telepathy) async {
    try {
      await _applyDenoiseModel(denoiseModel, telepathy);
    } catch (error) {
      DebugConsole.error('Could not use the noise suppression model '
          '$denoiseModel: ${errorText(error)}');
      denoiseModel = _denoiseModelInUse;
      denoiseModelRefused = true;
      notifyListeners();
    }
  }

  final Map<AudioDeviceDirection, String> _deviceSwitches = {};

  String? pendingDeviceName(AudioDeviceDirection direction) =>
      _deviceSwitches[direction];

  Future<void> selectDevice({
    required AudioDeviceDirection direction,
    required String? deviceId,
    required String name,
    required Telepathy telepathy,
    required SoundPlayer player,
  }) async {
    if (_deviceSwitches.containsKey(direction)) return;
    _deviceSwitches[direction] = name;
    notifyListeners();

    try {
      switch (direction) {
        case AudioDeviceDirection.input:
          await telepathy.setInputDevice(deviceId: deviceId);
          unawaited(updateInputDevice(deviceId, name: name));
        case AudioDeviceDirection.output:
          await telepathy.setOutputDevice(deviceId: deviceId);
          unawaited(updateOutputDevice(deviceId, name: name));
          try {
            await player.updateOutputDevice(deviceId: deviceId);
          } catch (error) {
            DebugConsole.error(
                'Failed to route sound effects: ${errorText(error)}');
          }
      }
    } finally {
      _deviceSwitches.remove(direction);
      notifyListeners();
    }
  }

  /// Selects the output device; null [deviceId] means the system default.
  Future<void> updateOutputDevice(String? deviceId, {String? name}) async {
    outputDeviceId = deviceId;
    final String? savedName =
        _outputDeviceName = deviceId == null ? null : name;
    notifyListeners();
    await Future.wait(<Future<void>>[
      _save(() => _setOptionalString('outputDeviceId', deviceId)),
      _save(() => _setOptionalString('outputDeviceName', savedName)),
    ]);
  }

  /// Selects the input device; null [deviceId] means the system default.
  Future<void> updateInputDevice(String? deviceId, {String? name}) async {
    inputDeviceId = deviceId;
    final String? savedName = _inputDeviceName = deviceId == null ? null : name;
    notifyListeners();
    await Future.wait(<Future<void>>[
      _save(() => _setOptionalString('inputDeviceId', deviceId)),
      _save(() => _setOptionalString('inputDeviceName', savedName)),
    ]);
  }

  /// Stores the current names of the selected devices. A device can be renamed,
  /// and a selection saved by an older version has no name.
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
    await Future.wait(<Future<void>>[
      if (inputChanged)
        _save(() => options.setString('inputDeviceName', inputName)),
      if (outputChanged)
        _save(() => options.setString('outputDeviceName', outputName)),
    ]);
  }

  static String? _nameOf(String? deviceId, List<AudioDevice> devices) {
    if (deviceId == null || deviceId.isEmpty) return null;
    for (final AudioDevice device in devices) {
      if (device.id == deviceId) return device.name;
    }
    return null;
  }

  final TurnQueue _writes = TurnQueue();

  /// Completes once every change made so far was written.
  Future<void> settled() => _writes.settled;

  /// Hands every change that waits for its turn to the store at once.
  void saveNow() => _writes.startWaiting();

  /// A setting applies from the moment it is chosen. One that cannot be saved
  /// is in use until the app quits, and the failure is only logged. Writes
  /// take turns, because a store may finish two of them in either order. Each
  /// [write] is a single one, so that it may start early.
  Future<void> _save(Future<void> Function() write) => _writes.add(() async {
        try {
          await write();
        } catch (error) {
          DebugConsole.error('Failed to save an audio setting: $error');
        }
      }, mayStartEarly: true);

  Future<void> _setOptionalString(String key, String? value) {
    return value == null ? options.remove(key) : options.setString(key, value);
  }
}
