import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_svg/flutter_svg.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:provider/single_child_widget.dart';
import 'package:telepathy/controllers/profiles/profiles_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/controllers/statistics_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/testing/mock_backend.dart' show MockContact;
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/calls/sound_effects.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/call/call_details_widget.dart';
import 'package:telepathy/widgets/call/room_details_widget.dart';
import 'package:telepathy/widgets/meters/gradient_chart.dart';

import '../../support/control_finders.dart';
import '../../support/fake_contact.dart';
import '../../support/mock_app.dart' show svgAsset;
import '../../support/scripted_backend.dart' hide SvgAwareAssetBundle;
import '../../support/test_page.dart';
import '../home/support/layout_harness.dart';

/// The backend of the harness, recording which calls it was asked to end.
class _EndingTelepathy extends FakeTelepathy {
  final List<int?> ended = <int?>[];

  /// The peer and volume of each change, of contacts and of others.
  final List<(String, double)> volumes = <(String, double)>[];

  @override
  Future<void> endCall({int? callId}) async => ended.add(callId);

  @override
  void setContactOutputVolume({required Contact contact}) =>
      volumes.add((contact.peerId(), contact.outputVolume()));

  @override
  void setMemberOutputVolume(
          {required String peerId, required double decibel}) =>
      volumes.add((peerId, decibel));

  @override
  void updateContact({required Contact contact}) {}
}

/// A sample of a room with these members and their latencies.
Statistics roomSample(Map<String, int?> latencies) => Statistics(
      inputLevel: 0,
      outputLevel: 0,
      latency: BigInt.from(latencies.values.nonNulls
          .fold<int>(0, (int a, int b) => a > b ? a : b)),
      uploadBandwidth: BigInt.from(1200 * latencies.length),
      downloadBandwidth: BigInt.from(2400 * latencies.length),
      loss: BigInt.zero,
      members: <MemberStatistics>[
        for (final MapEntry<String, int?>(:String key, :int? value)
            in latencies.entries)
          MemberStatistics(
            peerId: key,
            latency: value == null ? null : BigInt.from(value),
            uploadBandwidth: BigInt.from(1200),
            downloadBandwidth: BigInt.from(2400),
          ),
      ],
    );

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(Harness.loadAppFont);

  late Harness harness;
  late _EndingTelepathy telepathy;
  late StatisticsController statistics;

  setUp(() async {
    harness = await Harness.create();
    telepathy = _EndingTelepathy();
    statistics = StatisticsController();
    stubRootBundle(emptyAsset);
    outgoingSoundHandle = null;
    otherSoundHandle = null;
  });
  tearDown(() {
    outgoingSoundHandle = null;
    otherSoundHandle = null;
  });

  List<SingleChildWidget> providers() => <SingleChildWidget>[
        ChangeNotifierProvider<StateController>.value(
            value: harness.stateController),
        ChangeNotifierProvider<ProfilesController>.value(
            value: harness.profilesController),
        ChangeNotifierProvider<StatisticsController>.value(value: statistics),
        Provider<Telepathy>.value(value: telepathy),
        Provider<SoundPlayer>.value(value: FakeSoundPlayer()),
      ];

  group('the room panel', () {
    const String self = 'layout-peer-id';
    late Room room;
    late MockContact ada;

    setUp(() {
      room = Room(
        id: 'room-retro',
        peerIds: const <String>[self, 'peer-ada', 'peer-stranger'],
        nickname: 'Friday Retro · Q4',
      );
      harness.addRoom(room);
      ada = MockContact(peerId: 'peer-ada', nickname: 'Ada Lovelace');
      harness.addContact(ada);
    });

    List<String> rowsInOrder(WidgetTester tester, List<String> names) =>
        names.toList()
          ..sort((String a, String b) {
            // Names in one row differ by less, when only some have a second line.
            const double rowHeight = 40;
            final Offset first = tester.getTopLeft(find.text(a));
            final Offset second = tester.getTopLeft(find.text(b));
            return (first.dy - second.dy).abs() < rowHeight
                ? first.dx.compareTo(second.dx)
                : first.dy.compareTo(second.dy);
          });

    Future<void> open(WidgetTester tester,
        {bool showsStatistics = false}) async {
      await pumpPageInShell(
          tester, RoomDetailsWidget(showsStatistics: showsStatistics),
          bundle: SvgAwareAssetBundle(), providers: providers());
      await tester.pumpAndSettle();
    }

    testWidgets('shows nothing while no room is active',
        (WidgetTester tester) async {
      await open(tester);

      expect(find.byType(TpSurface), findsNothing);
      expect(find.textContaining('online'), findsNothing);
    });

    testWidgets('names the user, contacts and strangers, and who is missing',
        (WidgetTester tester) async {
      harness.stateController.setPendingRoom(room);
      harness.stateController.promotePendingCall();
      harness.stateController.roomJoin('peer-stranger');
      await open(tester);

      expect(find.text('Friday Retro · Q4'), findsOneWidget);
      expect(find.text('2/3 online'), findsOneWidget);
      expect(find.text('Offline'), findsOneWidget);
      expect(find.text('Anonymous'), findsOneWidget,
          reason: 'a member who is not a contact has no name here');
      expect(find.text('peer-stranger'), findsOneWidget,
          reason: 'the ID tells them from others without a name');
      // Those who are online come first, and the user last of them.
      expect(rowsInOrder(tester, <String>['Ada Lovelace', 'You', 'Anonymous']),
          <String>['Anonymous', 'You', 'Ada Lovelace']);

      harness.stateController.roomJoin('peer-ada');
      await tester.pump();
      expect(find.text('3/3 online'), findsOneWidget);
      expect(find.text('Offline'), findsNothing);
      expect(rowsInOrder(tester, <String>['Ada Lovelace', 'You', 'Anonymous']),
          <String>['Ada Lovelace', 'Anonymous', 'You']);
    });

    testWidgets('follows the latency of each member and the highest of them',
        (WidgetTester tester) async {
      harness.stateController
        ..setPendingRoom(room)
        ..promotePendingCall()
        ..roomJoin('peer-ada')
        ..roomJoin('peer-stranger');
      await open(tester, showsStatistics: true);
      expect(find.text('Max –'), findsOneWidget);

      statistics.setStatistics(roomSample(<String, int?>{
        'peer-ada': 24,
        'peer-stranger': null,
      }));
      await tester.pump();
      expect(find.text('24 ms'), findsOneWidget);
      expect(find.text('–'), findsOneWidget);
      expect(find.text('Max 24 ms'), findsOneWidget);
      // The phone has no call details, so the traffic is on the user's row.
      expect(find.text('2.40 KB'), findsOneWidget);
      expect(find.text('4.80 KB'), findsOneWidget);

      statistics.setStatistics(roomSample(<String, int?>{
        'peer-ada': 31,
        'peer-stranger': 212,
      }));
      await tester.pump();
      expect(find.text('31 ms'), findsOneWidget);
      expect(find.text('212 ms'), findsOneWidget);
      expect(find.text('Max 212 ms'), findsOneWidget);
    });

    testWidgets('fits long traffic numbers on a small phone with large text',
        (WidgetTester tester) async {
      harness.stateController
        ..setPendingRoom(room)
        ..promotePendingCall();
      statistics.setStatistics(Statistics(
        inputLevel: 0,
        outputLevel: 0,
        latency: BigInt.zero,
        uploadBandwidth: BigInt.from(123400000),
        downloadBandwidth: BigInt.from(99900000),
        loss: BigInt.zero,
        members: const <MemberStatistics>[],
      ));
      tester.platformDispatcher.textScaleFactorTestValue = 2;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      await pumpPageInShell(
          tester,
          const Center(
            child: SizedBox(
                width: 280,
                height: 170,
                child: RoomDetailsWidget(showsStatistics: true)),
          ),
          bundle: SvgAwareAssetBundle(),
          providers: providers());
      await tester.pumpAndSettle();

      final Rect panel = tester.getRect(find.byType(RoomDetailsWidget));
      for (final String value in <String>['You', '0.12 GB', '99.9 MB']) {
        final Rect text = tester.getRect(find.text(value));
        expect(text.left, greaterThan(panel.left), reason: value);
        expect(text.right, lessThan(panel.right), reason: value);
      }
    });

    testWidgets(
        'sets the volume of a contact and of a stranger from their rows',
        (WidgetTester tester) async {
      harness.stateController
        ..setPendingRoom(room)
        ..promotePendingCall()
        ..roomJoin('peer-ada')
        ..roomJoin('peer-stranger')
        ..updateSession((
          'peer-ada',
          const SessionStatus.connected(relayed: true, remoteAddress: 'relay')
        ));
      statistics.setStatistics(
          roomSample(<String, int?>{'peer-ada': 24, 'peer-stranger': 87}));
      await open(tester);

      await tester.tap(find.text('Ada Lovelace'));
      await tester.pumpAndSettle();
      expect(find.text('0 dB'), findsOneWidget);
      expect(find.text('Relayed'), findsOneWidget);
      expect(find.text('1.20 KB'), findsOneWidget);
      expect(find.text('2.40 KB'), findsOneWidget);
      final Rect slider = tester.getRect(findSlider());
      await tester.tapAt(slider.centerRight - const Offset(1, 0));
      await tester.pumpAndSettle();
      expect(ada.outputVolume(), 15);
      expect(telepathy.volumes, <(String, double)>[('peer-ada', 15)]);
      expect(find.text('+15 dB'), findsNWidgets(2),
          reason: 'the row behind the menu shows it too');

      await tester.tapAt(Offset.zero);
      await tester.pumpAndSettle();
      expect(findSlider(), findsNothing);

      await tester.tap(find.text('Anonymous'));
      await tester.pumpAndSettle();
      await tester.drag(findSlider(), const Offset(-400, 0));
      await tester.pumpAndSettle();
      expect(telepathy.volumes.last, ('peer-stranger', -15));
      expect(harness.profilesController.volumeOf('peer-stranger'), -15);
      expect(find.text('peer-stranger · -15 dB'), findsOneWidget);
    });

    testWidgets('has a menu for the keyboard, which survives a move of its row',
        (WidgetTester tester) async {
      harness.stateController
        ..setPendingRoom(room)
        ..promotePendingCall()
        ..roomJoin('peer-stranger');
      await open(tester);

      Future<void> press(LogicalKeyboardKey key) async {
        await tester.sendKeyEvent(key);
        await tester.pumpAndSettle();
      }

      await press(LogicalKeyboardKey.tab);
      await press(LogicalKeyboardKey.tab);
      await press(LogicalKeyboardKey.enter);
      await press(LogicalKeyboardKey.arrowRight);
      await press(LogicalKeyboardKey.arrowRight);
      await press(LogicalKeyboardKey.arrowLeft);
      expect(telepathy.volumes.last, ('peer-stranger', 0.5));
      expect(
          tester.getSemantics(findSlider()),
          isSemantics(
              label: 'Volume of Anonymous',
              value: '+0.5 dB',
              increasedValue: '+1 dB',
              decreasedValue: '0 dB'));

      await press(LogicalKeyboardKey.arrowLeft);
      expect(telepathy.volumes.last, ('peer-stranger', 0));
      expect(find.text('peer-stranger'), findsOneWidget,
          reason: 'the row names a volume only when there is one');
      await press(LogicalKeyboardKey.arrowRight);

      // Ada comes before the stranger now.
      harness.stateController.roomJoin('peer-ada');
      await tester.pumpAndSettle();
      expect(findSlider(), findsOneWidget);

      await press(LogicalKeyboardKey.arrowDown);
      expect(telepathy.volumes.last, ('peer-stranger', 0.5),
          reason: 'down leaves the slider');
      await press(LogicalKeyboardKey.enter);
      expect(find.textContaining('Block peer-str'), findsOneWidget);
    });

    testWidgets('leaves by ending the call, and cancels a join still out',
        (WidgetTester tester) async {
      final FakeStartOperation join = FakeStartOperation();
      harness.stateController.setPendingRoom(room, join);
      harness.stateController.promotePendingCall();
      expect(harness.stateController.takesEventOf(4), isTrue);
      await open(tester);

      await tester.tap(buttonOf(find.bySemanticsLabel('End call icon')));
      await tester.pumpAndSettle();

      expect(join.cancelled, isTrue);
      expect(telepathy.ended, <int?>[4]);
      expect(harness.stateController.activeRoom, isNull);
      expect(harness.stateController.callLifecycle, CallLifecycle.ending,
          reason: 'the join request has not settled yet');
      harness.stateController.settleStart(null);
      await tester.pump(const Duration(seconds: 1));
    });
  });

  group('the call details', () {
    Future<void> open(WidgetTester tester, double height) async {
      await pumpPageInShell(
        tester,
        Center(
            child: SizedBox(
                width: 300, height: height, child: const CallDetailsWidget())),
        bundle: SvgAwareAssetBundle(),
        providers: providers(),
      );
      await tester.pump();
    }

    testWidgets('keep the loss chart from a height of 240 px',
        (WidgetTester tester) async {
      await open(tester, 240);
      expect(find.byType(GradientMiniLineChart), findsOneWidget);

      await open(tester, 239.5);
      expect(find.byType(GradientMiniLineChart), findsNothing);
      expect(find.text('Input level'), findsOneWidget);
      expect(tester.takeException(), isNull);
    });

    testWidgets('are headed by the kind of call and its status',
        (WidgetTester tester) async {
      await open(tester, 260);
      expect(find.text('Call inactive'), findsOneWidget);

      final FakeContact ada =
          FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
      harness.stateController.setPendingContact(ada);
      harness.stateController.setStatus('Connecting');
      await tester.pump();
      expect(find.text('Call connecting'), findsOneWidget);

      harness.stateController.endOfCall();
      harness.stateController.setPendingRoom(Room(
          id: 'r', peerIds: const <String>['peer-ada'], nickname: 'Retro'));
      harness.stateController.promotePendingCall();
      harness.stateController.setStatus('Waiting for peers');
      await tester.pump();
      expect(find.text('Room waiting for peers'), findsOneWidget);
      await tester.pump(const Duration(seconds: 1));
    });

    testWidgets('color the latency from good to bad',
        (WidgetTester tester) async {
      await open(tester, 260);
      final TpColors colors = TpThemeData.dark().colors;
      for (final (int latency, Color color) in <(int, Color)>[
        (0, colors.meterLow),
        (100, colors.meterMid),
        (200, colors.meterHigh),
      ]) {
        statistics.setStatistics(Statistics(
          inputLevel: 0,
          outputLevel: 0,
          latency: BigInt.from(latency),
          uploadBandwidth: BigInt.zero,
          downloadBandwidth: BigInt.zero,
          loss: BigInt.zero,
          members: const <MemberStatistics>[],
        ));
        await tester.pump();
        expect(tester.widget<SvgPicture>(svgAsset('Latency.svg')).colorFilter,
            ColorFilter.mode(color, BlendMode.srcIn),
            reason: '$latency ms');
      }
    });

    testWidgets('show the latest latency and bandwidth',
        (WidgetTester tester) async {
      await open(tester, 260);
      expect(find.text('0 ms'), findsOneWidget);
      expect(find.text('?'), findsNWidgets(2));

      statistics.setStatistics(Statistics(
        inputLevel: 0.4,
        outputLevel: 0.6,
        latency: BigInt.from(87),
        uploadBandwidth: BigInt.from(48200),
        downloadBandwidth: BigInt.from(2500000),
        loss: BigInt.from(3),
        members: const <MemberStatistics>[],
      ));
      await tester.pump();

      expect(find.text('87 ms'), findsOneWidget);
      expect(find.text('48.2 KB'), findsOneWidget);
      expect(find.text('2.50 MB'), findsOneWidget);
      final GradientMiniLineChart chart =
          tester.widget(find.byType(GradientMiniLineChart));
      expect(chart.values.last, 3);
      expect(chart.maxValue, 3);
      expect(chart.version, 1);
    });
  });
}
