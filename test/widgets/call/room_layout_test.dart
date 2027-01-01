import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/models/index.dart';

import '../../support/fake_contact.dart';
import '../home/support/layout_harness.dart';

void main() {
  setUpAll(Harness.loadAppFont);

  late Harness harness;

  setUp(() async {
    harness = await Harness.create();
    harness.addContact(FakeContact(id: 'peer-1', contactNickname: 'Contact 1'));
  });

  for (final Size window in const <Size>[
    Size(320, 480),
    Size(390, 844),
    Size(640, 360),
    Size(645, 720),
    Size(900, 640),
    Size(1920, 1080),
  ]) {
    for (final double textScale in const <double>[1, 2]) {
      testWidgets(
          'a full room fits at ${window.width.toInt()}x${window.height.toInt()} '
          'with ${textScale}x text', (WidgetTester tester) async {
        final List<String> others = <String>[
          for (int i = 1; i < Room.maxMembers; i++) 'peer-$i',
        ];
        final Room room = Room(
            id: 'all-hands',
            nickname: 'Quarterly all-hands of every office',
            peerIds: <String>['layout-peer-id', ...others]);
        harness.addRoom(room);
        harness.stateController
          ..setPendingRoom(room)
          ..promotePendingCall();
        others.forEach(harness.stateController.roomJoin);
        tester.platformDispatcher.textScaleFactorTestValue = textScale;
        addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
        setCanvasSize(tester, window);
        await pumpApp(tester, harness);

        // An overflow fails the test.
        expect(find.text('256/256 online'), findsOneWidget);
        expect(find.text('Contact 1').hitTestable(), findsOneWidget);
      }, variant: TargetPlatformVariant.only(TargetPlatform.android));
    }
  }
}
