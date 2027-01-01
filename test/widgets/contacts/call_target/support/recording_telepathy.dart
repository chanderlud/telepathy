import 'dart:async';

import 'package:flutter/services.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/types.dart';

class FakeStartOperation implements StartOperation {
  bool cancelled = false;

  @override
  void cancel() {
    cancelled = true;
  }

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

class RecordingTelepathy implements Telepathy {
  final List<FakeStartOperation> startOperations = [];

  final List<Completer<PreparedIdentitySwitch>> prepareIdentitySwitchCallers =
      [];
  final Completer<void> prepareIdentitySwitchEntered = Completer<void>();

  /// The test completes these, so that it can race them against a rebuild.
  final List<Completer<int?>> startCallCallers = [];
  final List<Contact> startCallContacts = [];

  final List<Completer<int?>> joinRoomCallers = [];
  final List<List<String>> joinRoomMemberStrings = [];
  int endCallCalls = 0;
  final List<int?> endedCallIds = [];
  int startSessionCalls = 0;
  int stopSessionCalls = 0;
  int setContactOutputVolumeCalls = 0;
  int commitIdentitySwitchCalls = 0;
  Completer<void>? endCallCompleter;
  final List<bool> mutedValues = [];
  final List<bool> deafenedValues = [];

  void recordCommit() {
    commitIdentitySwitchCalls += 1;
  }

  @override
  Future<int?> startCall({
    required Contact contact,
    required StartOperation operation,
  }) {
    final completer = Completer<int?>();
    startCallCallers.add(completer);
    startCallContacts.add(contact);
    return completer.future;
  }

  @override
  Future<int?> joinRoom({
    required List<String> memberStrings,
    required StartOperation operation,
  }) {
    final completer = Completer<int?>();
    joinRoomCallers.add(completer);
    joinRoomMemberStrings.add(memberStrings);
    return completer.future;
  }

  @override
  Future<void> audioTest() async {}
  @override
  ChatMessage buildChat(
          {required Contact contact,
          required String text,
          required List<(String, Uint8List)> attachments}) =>
      throw UnimplementedError();
  @override
  Future<void> endCall({int? callId}) {
    endCallCalls += 1;
    endedCallIds.add(callId);
    return endCallCompleter?.future ?? Future<void>.value();
  }

  @override
  Future<(List<AudioDevice>, List<AudioDevice>)> listDevices() async =>
      (<AudioDevice>[], <AudioDevice>[]);
  @override
  StartOperation newStartOperation() {
    final operation = FakeStartOperation();
    startOperations.add(operation);
    return operation;
  }

  @override
  void pauseStatistics() {}
  @override
  NetworkSettings networkSettings() =>
      const NetworkSettings(listenPort: 0, bindAddresses: <String>['0.0.0.0']);

  @override
  Future<AppliedNetworkSettings> applyNetworkSettings(
          {required NetworkSettings settings}) async =>
      AppliedNetworkSettings(settings: settings);

  @override
  void setCodecConfig({required CodecConfig config}) {}

  @override
  Future<void> restartManager() async {}

  @override
  Future<PreparedIdentitySwitch> prepareIdentitySwitch(
      {required List<int> targetKey,
      required List<Contact> targetContacts,
      required List<String> targetBlocked}) {
    final completer = Completer<PreparedIdentitySwitch>();
    prepareIdentitySwitchCallers.add(completer);
    if (!prepareIdentitySwitchEntered.isCompleted) {
      prepareIdentitySwitchEntered.complete();
    }
    return completer.future;
  }

  @override
  Object? noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
  @override
  void resumeStatistics() {}
  @override
  Future<void> sendChat({required ChatMessage message}) async {}
  @override
  void setMemberOutputVolume(
      {required String peerId, required double decibel}) {}

  @override
  void setContactOutputVolume({required Contact contact}) {
    setContactOutputVolumeCalls += 1;
  }

  @override
  void setDeafened({required bool deafened}) {
    deafenedValues.add(deafened);
  }

  @override
  void setDenoise({required bool denoise}) {}
  @override
  void setEfficiencyMode({required bool enabled}) {}
  @override
  Future<void> setIdentity(
      {required List<int> key,
      required List<Contact> contacts,
      required List<String> blocked}) async {}
  @override
  Future<void> setInputDevice({String? deviceId}) async {}
  @override
  void setInputVolume({required double decibel}) {}
  @override
  Future<void> setModel({Uint8List? model}) async {}
  @override
  void setMuted({required bool muted}) {
    mutedValues.add(muted);
  }

  @override
  Future<void> setOutputDevice({String? deviceId}) async {}
  @override
  void setOutputVolume({required double decibel}) {}
  @override
  void setPlayCustomRingtones({required bool play}) {}
  @override
  void setRmsThreshold({required double decimal}) {}
  @override
  void setCustomRingtone({Uint8List? ringtone}) {}
  @override
  Future<void> shutdown() async {}
  @override
  Future<void> startManager() async {}
  @override
  Future<VideoStartOutcome> requestVideoSource({
    required Contact contact,
    required VideoSource source,
  }) async =>
      const VideoStartOutcome.noSession();

  @override
  Future<VideoStopOutcome> stopVideoSource({
    required VideoSessionIdentity identity,
  }) async =>
      VideoStopOutcome.notFound;

  @override
  Future<void> startSession({required Contact contact}) async {
    startSessionCalls += 1;
  }

  @override
  Future<void> stopSession({required Contact contact}) async {
    stopSessionCalls += 1;
  }

  @override
  void dispose() {}
  @override
  bool get isDisposed => false;
}
