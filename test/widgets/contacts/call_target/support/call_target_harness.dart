import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/controllers/profiles/profiles_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/controllers/statistics_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/types.dart';

import '../../../../support/control_finders.dart';
import '../../../../support/test_page.dart';

/// Resolves the outgoing ringtone to an empty payload.
void stubOutgoingRingtone(WidgetTester tester) {
  TestWidgetsFlutterBinding.ensureInitialized();
  tester.binding.defaultBinaryMessenger.setMockMessageHandler(
    'flutter/assets',
    (ByteData? message) async {
      return ByteData(0);
    },
  );
}

/// The SVG parser throws on the empty payload of [stubOutgoingRingtone], so
/// `.svg` requests get a minimal SVG.
class SvgAwareAssetBundle extends CachingAssetBundle {
  @override
  Future<ByteData> load(String key) async {
    if (key.endsWith('.svg')) {
      const minimalSvg = '<svg viewBox="0 0 10 10"></svg>';
      final Uint8List bytes = Uint8List.fromList(utf8.encode(minimalSvg));
      return bytes.buffer.asByteData();
    }
    return ByteData(0);
  }
}

Widget callTargetHarness({
  required Widget child,
  required StateController stateController,
  required ProfilesController profilesController,
  required Telepathy telepathy,
  required SoundPlayer player,
}) {
  return buildPageInShell(
    child,
    bundle: SvgAwareAssetBundle(),
    providers: [
      ChangeNotifierProvider<StatisticsController>(
          create: (_) => StatisticsController()),
      ChangeNotifierProvider<StateController>.value(value: stateController),
      ChangeNotifierProvider<ProfilesController>.value(
        value: profilesController,
      ),
      Provider<Telepathy>.value(value: telepathy),
      Provider<SoundPlayer>.value(value: player),
    ],
  );
}

/// The call button of the contact or room row. Rows show it only while
/// idle; an active or pending row shows the 'End call icon' instead.
final Finder callButton = buttonOf(find.bySemanticsLabel('Call icon'));

/// The call button inside the row keyed [rowKey].
Finder callButtonIn(Key rowKey) => buttonOf(find.descendant(
    of: find.byKey(rowKey), matching: find.bySemanticsLabel('Call icon')));

/// Mark the contact as `Connected` so the call icon renders; otherwise the
/// widget shows the Offline icon and there is no target to tap.
void markContactConnected(StateController controller, Contact contact) {
  controller.updateSession(
    (
      contact.peerId(),
      const SessionStatus.connected(relayed: true, remoteAddress: '127.0.0.1')
    ),
  );
}

Future<void> flushAsync(WidgetTester tester) async {
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 16));
}

/// `RoomWidget` reads the controller while building, which throws before
/// `init()` has run. Call this after the mock storage is installed.
Future<ProfilesController> seededProfilesController() async {
  const String profileId = 'call-target-test-profile';
  const FlutterSecureStorage storage = FlutterSecureStorage();
  final options = SharedPreferencesAsync();

  await storage.write(
    key: '$profileId-keypair',
    value: base64Encode(List<int>.generate(32, (int index) => index)),
  );
  await storage.write(
      key: '$profileId-peerId', value: 'call-target-self-peer-id');
  await storage.write(key: '$profileId-nickname', value: 'Call Target User');
  await storage.write(key: '$profileId-contacts', value: '{}');
  await storage.write(key: '$profileId-rooms', value: '{}');
  await options.setStringList('profilesV2', const <String>[profileId]);
  await options.setString('activeProfile', profileId);

  final controller = ProfilesController(
    storage: storage,
    options: options,
    roomHasher: ({required List<String> peers}) => peers.join('|'),
    peerIdDeriver: ({required key}) => 'call-target-self-peer-id',
  );
  await controller.init(const <String>[]);
  addTearDown(controller.dispose);
  return controller;
}

Future<ProfilesController> seedActiveProfile() async {
  const String profileId = 'room-hangup-regression-profile';
  const FlutterSecureStorage storage = FlutterSecureStorage();
  final options = SharedPreferencesAsync();

  await storage.write(
    key: '$profileId-keypair',
    value: base64Encode(List<int>.generate(32, (int index) => index)),
  );
  await storage.write(key: '$profileId-peerId', value: 'room-hangup-peer-id');
  await storage.write(key: '$profileId-nickname', value: 'Room Hangup User');
  await storage.write(key: '$profileId-contacts', value: '{}');
  await storage.write(key: '$profileId-rooms', value: '{}');
  await options.setStringList('profilesV2', const <String>[profileId]);
  await options.setString('activeProfile', profileId);

  final controller = ProfilesController(
    storage: storage,
    options: options,
    roomHasher: ({required List<String> peers}) => peers.join('|'),
    peerIdDeriver: ({required key}) => 'room-hangup-peer-id',
  );
  await controller.init(const <String>[]);
  expect(controller.hasActiveProfile, isTrue,
      reason: 'persisted fixture must initialize an active profile');
  addTearDown(controller.dispose);
  return controller;
}
