import 'dart:io' show InternetAddress;

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/screens/settings/sections/networking/networking.dart';

import '../../../../../support/test_page.dart';

extension NetworkingPage on WidgetTester {
  // Wide enough for the two-column layout.
  static const BoxConstraints _testConstraints = BoxConstraints(
    maxWidth: 1200,
    maxHeight: 1000,
  );

  Future<void> pumpNetworkSettings({
    required NetworkSettingsController controller,
    required StateController stateController,
    required Telepathy telepathy,
  }) async {
    return pumpPageInShell(
      this,
      const SingleChildScrollView(
        child: NetworkSettingsSection(constraints: _testConstraints),
      ),
      providers: [
        ChangeNotifierProvider<NetworkSettingsController>.value(
          value: controller,
        ),
        ChangeNotifierProvider<StateController>.value(
          value: stateController,
        ),
        Provider<Telepathy>.value(value: telepathy),
      ],
    );
  }
}

/// What the form says about a [server] it refuses.
String needsHttps(String server) =>
    '$server needs a valid https:// URL. HTTP is only allowed for localhost or a private IP address.';

/// The text field currently showing [text].
Finder fieldShowing(String text) => find.byWidgetPredicate(
      (Widget widget) =>
          widget is EditableText && widget.controller.text == text,
      description: 'text field showing "$text"',
    );

/// The real controller, with the settings a user starts from.
NetworkSettingsController networkController() =>
    NetworkSettingsController(options: SharedPreferencesAsync())
      ..networkSettings = const NetworkSettings(
        listenPort: 40142,
        bindAddresses: <String>['0.0.0.0', '::'],
      );

class FakeTelepathy implements Telepathy {
  /// Why the core does not take the next settings over.
  NetworkSettingsError? refusal;

  /// Why the core cannot connect with settings it took over.
  String? connectionError;

  /// The settings as the core writes them, if that differs from what it was given.
  NetworkSettings? written;

  /// The restart that a save waits for.
  Future<void>? restart;

  /// The settings the core took over, oldest first.
  final List<NetworkSettings> applied = <NetworkSettings>[];

  @override
  bool get isDisposed => false;

  @override
  void dispose() {}

  @override
  bool answerCall({required int promptId, required bool accept}) => false;

  @override
  Future<void> audioTest() async {}

  @override
  ChatMessage buildChat({
    required Contact contact,
    required String text,
    required List<(String, Uint8List)> attachments,
  }) {
    throw UnimplementedError();
  }

  @override
  Future<void> endCall({int? callId}) async {}

  @override
  Future<int?> joinRoom({
    required List<String> memberStrings,
    required StartOperation operation,
  }) async =>
      null;

  @override
  Future<(List<AudioDevice>, List<AudioDevice>)> listDevices() async =>
      (<AudioDevice>[], <AudioDevice>[]);

  @override
  StartOperation newStartOperation() => throw UnimplementedError();

  @override
  void pauseStatistics() {}

  @override
  NetworkSettings networkSettings() => throw UnimplementedError();

  /// Checks the addresses as the core does.
  @override
  Future<AppliedNetworkSettings> applyNetworkSettings(
      {required NetworkSettings settings}) async {
    if (refusal case final NetworkSettingsError error) {
      await restart;
      throw error;
    }
    for (final String address in settings.bindAddresses) {
      if (InternetAddress.tryParse(address) == null) {
        throw NetworkSettingsError(
          field: NetworkSettingsField.bindAddresses,
          message: 'invalid IP literal: $address',
        );
      }
    }
    await restart;
    applied.add(settings);
    return AppliedNetworkSettings(
        settings: written ?? settings, connectionError: connectionError);
  }

  @override
  void setCodecConfig({required CodecConfig config}) {}

  @override
  Future<void> restartManager() async {}

  @override
  Future<PreparedIdentitySwitch> prepareIdentitySwitch(
          {required List<int> targetKey,
          required List<Contact> targetContacts,
          required List<String> targetBlocked}) async =>
      throw UnimplementedError();

  @override
  void resumeStatistics() {}

  @override
  Future<void> sendChat({required ChatMessage message}) async {}

  @override
  void setContactOutputVolume({required Contact contact}) {}

  @override
  void setMemberOutputVolume(
      {required String peerId, required double decibel}) {}

  @override
  void setDeafened({required bool deafened}) {}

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
  void updateContact({required Contact contact}) {}

  @override
  Future<void> setInputDevice({String? deviceId}) async {}

  @override
  void setInputVolume({required double decibel}) {}

  @override
  Future<void> setModel({Uint8List? model}) async {}

  @override
  void setMuted({required bool muted}) {}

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
  Future<int?> startCall({
    required Contact contact,
    required StartOperation operation,
  }) async =>
      null;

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
  Future<void> startSession({required Contact contact}) async {}

  @override
  Future<void> stopSession({required Contact contact}) async {}

  @override
  Future<void> blockPeer({required String peerId}) async {}

  @override
  void unblockPeer({required String peerId}) {}
}
