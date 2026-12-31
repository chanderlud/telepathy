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

  @override
  Future<void> endCall({int? callId}) async => ended.add(callId);
}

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

    setUp(() {
      room = Room(
        id: 'room-retro',
        peerIds: const <String>[self, 'peer-ada', 'peer-stranger'],
        nickname: 'Friday Retro · Q4',
      );
      harness.addRoom(room);
      harness.addContact(
          FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace'));
    });

    Future<void> open(WidgetTester tester) async {
      await pumpPageInShell(tester, const RoomDetailsWidget(),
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
      expect(find.text('2 online'), findsOneWidget);
      expect(find.text('1 offline'), findsOneWidget);
      expect(find.text('You'), findsOneWidget);
      expect(find.text('Anonymous'), findsOneWidget,
          reason: 'a member who is not a contact has no name here');
      expect(find.text('Ada Lovelace'), findsOneWidget);
      // The chips are listed online first.
      expect(tester.getTopLeft(find.text('Anonymous')).dy,
          lessThan(tester.getTopLeft(find.text('Ada Lovelace')).dy));

      harness.stateController.roomJoin('peer-ada');
      await tester.pump();
      expect(find.text('3/3 online'), findsOneWidget);
      expect(find.textContaining('offline'), findsNothing,
          reason: 'nobody is missing, so the section is gone');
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
