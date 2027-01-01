import 'dart:async';

import 'package:collection/collection.dart';
import 'package:flutter/foundation.dart' show ChangeNotifier, kIsWeb;
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/logging/frontend_errors.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/rust/flutter.dart';

class AudioDevices extends ChangeNotifier {
  final Telepathy telepathy;
  Timer? periodicTimer;

  late List<AudioDevice> _inputDevices = [];
  late List<AudioDevice> _outputDevices = [];
  bool _hasLoadedDevices = false;

  final ListEquality<AudioDevice> _listEquality =
      const ListEquality<AudioDevice>();
  bool _refreshing = false;
  bool _disposed = false;

  List<AudioDevice> get inputDevices =>
      [const AudioDevice(name: 'Default', id: ''), ..._inputDevices];

  List<AudioDevice> get outputDevices =>
      [const AudioDevice(name: 'Default', id: ''), ..._outputDevices];

  bool get hasLoadedDevices => _hasLoadedDevices;

  AudioDevices({required this.telepathy}) {
    DebugConsole.debug('AudioDevices created');
    unawaited(updateDevices());
  }

  @override
  void dispose() {
    _disposed = true;
    periodicTimer?.cancel();
    periodicTimer = null;
    super.dispose();
  }

  Future<void> updateDevices() async {
    if (kIsWeb) return;
    if (_refreshing) return;
    _refreshing = true;
    try {
      var (inputDevices, outputDevices) = await telepathy.listDevices();
      // The timer is cancelled on disposal, but a request it sent is not.
      if (_disposed) return;

      bool notify = false;

      if (!_hasLoadedDevices) {
        _hasLoadedDevices = true;
        notify = true;
      }

      if (!_listEquality.equals(_inputDevices, inputDevices)) {
        _inputDevices = inputDevices;
        notify = true;
      }

      if (!_listEquality.equals(_outputDevices, outputDevices)) {
        _outputDevices = outputDevices;
        notify = true;
      }

      if (notify) {
        notifyListeners();
      }
    } catch (e, st) {
      DebugConsole.debug(
          'Failed to update audio devices: ${errorText(e)}\n$st');
    } finally {
      _refreshing = false;
    }
  }

  void startUpdates() {
    if (kIsWeb) return;
    periodicTimer?.cancel();
    periodicTimer = Timer.periodic(const Duration(milliseconds: 500), (timer) {
      unawaited(updateDevices());
    });
  }

  void pauseUpdates() {
    periodicTimer?.cancel();
    periodicTimer = null;
  }
}
