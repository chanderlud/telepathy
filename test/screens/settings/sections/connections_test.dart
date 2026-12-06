import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/testing/mock_backend.dart' show MockSecurity;
import 'package:telepathy/screens/settings/sections/connections.dart';
import 'package:telepathy/widgets/common/custom_switch.dart';

import '../../../support/fake_contact.dart';
import '../../../widgets/home/support/layout_harness.dart';

/// Records policy changes and serves a fixed connection snapshot; the Rust core is
/// not loaded in widget tests.
class _RecordingTelepathy implements Telepathy {
  _RecordingTelepathy(this.details);

  final List<ConnectionDetails> details;
  final List<EncryptionPolicy> policies = [];

  @override
  void setEncryptionPolicy({required EncryptionPolicy policy}) =>
      policies.add(policy);

  @override
  Future<List<ConnectionDetails>> connectionDetails() async => details;

  @override
  Object? noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

const String anaPeerId =
    '8d0e1218023dcd32bdf5f1f6250915fa131f165b4a088d83d38b01399c4e9e18';
const String roomPeerId =
    'c0ffee0123456789abcdef0123456789abcdef0123456789abcdef0123456789';

PathDetails path(PathKind kind, String address,
        {required bool selected,
        required int rtt,
        int sent = 7312,
        int lost = 14}) =>
    PathDetails(
      kind: kind,
      address: address,
      selected: selected,
      rttMs: BigInt.from(rtt),
      sentPackets: BigInt.from(sent),
      lostPackets: BigInt.from(lost),
      congestionWindow: BigInt.from(38400),
      congestionEvents: BigInt.from(3),
      bandwidthEstimate: BigInt.from(8100000),
    );

final List<ConnectionDetails> liveSessions = [
  ConnectionDetails(
    peerId: anaPeerId,
    security: MockSecurity.hybrid,
    connectedSeconds: BigInt.from(768),
    uploadBytesPerSecond: BigInt.from(4100),
    downloadBytesPerSecond: BigInt.from(3900),
    paths: [
      path(PathKind.relay, 'usw1-1',
          selected: false, rtt: 88, sent: 52, lost: 0),
      path(PathKind.directIpv4, '192.168.1.42:41873', selected: true, rtt: 41),
    ],
  ),
  ConnectionDetails(
    peerId: roomPeerId,
    security: MockSecurity.classical,
    connectedSeconds: BigInt.from(95),
    uploadBytesPerSecond: BigInt.zero,
    downloadBytesPerSecond: BigInt.zero,
    paths: [path(PathKind.relay, 'euc1-1', selected: true, rtt: 96)],
  ),
];

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(Harness.loadAppFont);

  Future<(Harness, _RecordingTelepathy)> pumpSection(
      WidgetTester tester, List<ConnectionDetails> details,
      {double width = 650}) async {
    final harness = await Harness.create();
    harness.addContact(FakeContact(id: anaPeerId, contactNickname: 'Ana Lima'));
    final telepathy = _RecordingTelepathy(details);
    setCanvasSize(tester, Size(width + 40, 900));
    await tester.pumpWidget(MultiProvider(
      providers: [
        ChangeNotifierProvider<ProfilesController>.value(
            value: harness.profilesController),
        ChangeNotifierProvider<PreferencesController>.value(
            value: harness.preferencesController),
        ChangeNotifierProvider<InterfaceController>.value(
            value: harness.interfaceController),
        Provider<Telepathy>.value(value: telepathy),
      ],
      child: MaterialApp(
        theme: ThemeData(fontFamily: 'Nunito'),
        home: Scaffold(
          body: SingleChildScrollView(
            child: SizedBox(width: width, child: const ConnectionsSettings()),
          ),
        ),
      ),
    ));
    await tester.pump();
    return (harness, telepathy);
  }

  // The section polls every second; unmount it so no timer outlives the test.
  Future<void> unmount(WidgetTester tester) =>
      tester.pumpWidget(const SizedBox());

  testWidgets('post-quantum only is applied, persisted, and explained',
      (WidgetTester tester) async {
    final (harness, telepathy) = await pumpSection(tester, const []);

    expect(find.textContaining("web app can't connect"), findsNothing);
    await tester.tap(find.byType(CustomSwitch));
    await tester.pump();

    expect(telepathy.policies, [EncryptionPolicy.requirePostQuantum]);
    expect(harness.preferencesController.encryptionPolicy,
        EncryptionPolicy.requirePostQuantum);
    final reloaded = PreferencesController(options: SharedPreferencesAsync());
    await tester.runAsync(reloaded.init);
    expect(reloaded.encryptionPolicy, EncryptionPolicy.requirePostQuantum,
        reason: 'the choice survives a restart');
    expect(find.textContaining("web app can't connect"), findsOneWidget);

    await tester.tap(find.byType(CustomSwitch));
    await tester.pump();
    expect(telepathy.policies.last, EncryptionPolicy.preferPostQuantum);
    expect(find.textContaining("web app can't connect"), findsNothing);
    await unmount(tester);
  });

  testWidgets('live sessions list their encryption and expand to paths',
      (WidgetTester tester) async {
    await pumpSection(tester, liveSessions);

    expect(find.text('Ana Lima'), findsOneWidget);
    expect(find.text('Room member · c0ff…6789'), findsOneWidget);
    expect(find.text('PQ'), findsOneWidget);
    expect(find.text('Classical'), findsOneWidget);
    // Route and RTT come from the selected path, not the first one.
    expect(find.text('Direct'), findsOneWidget);
    expect(find.text('41 ms'), findsOneWidget);
    expect(find.text('4.1 / 3.9 KB/s'), findsOneWidget);
    expect(find.text('X25519MLKEM768'), findsNothing);

    await tester.tap(find.text('Ana Lima'));
    await tester.pump();
    expect(find.text('X25519MLKEM768'), findsOneWidget);
    expect(find.text('TLS13_AES_256_GCM_SHA384'), findsOneWidget);
    expect(find.text('12 min 48 s'), findsOneWidget);
    expect(find.text('192.168.1.42:41873'), findsOneWidget);
    expect(find.text('Direct IPv4'), findsOneWidget);
    expect(find.text('8.1 Mb/s'), findsOneWidget);
    await unmount(tester);
  });

  testWidgets('phone width keeps every column inside the table',
      (WidgetTester tester) async {
    // A RenderFlex overflow fails the test, so this pins the compact layout.
    await pumpSection(tester, liveSessions, width: 350);

    expect(find.text('Classical'), findsNothing,
        reason: 'narrow tables show the shield without a label');
    expect(find.bySemanticsLabel('Classical encryption'), findsOneWidget);
    expect(find.bySemanticsLabel('Post-quantum encryption'), findsOneWidget);
    expect(find.text('Relay'), findsOneWidget);
    await unmount(tester);
  });

  testWidgets('no sessions shows an empty state', (WidgetTester tester) async {
    await pumpSection(tester, const []);
    expect(find.textContaining('No active connections'), findsOneWidget);
    await unmount(tester);
  });
}
