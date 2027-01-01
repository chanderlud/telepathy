import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/chat/chat_controller.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/call/call_controls.dart';
import 'package:telepathy/widgets/call/room_details_widget.dart';
import 'package:telepathy/widgets/chat/chat_widget.dart';
import 'package:telepathy/widgets/contacts/contact_widget.dart';
import 'package:telepathy/widgets/contacts/contacts_list.dart';
import 'package:telepathy/widgets/home/home_tab_view.dart';

import '../../support/control_finders.dart';
import '../../support/fake_contact.dart';
import '../chat/support/received_chat.dart';
import 'support/layout_harness.dart';

/// Phones in landscape and a tablet that is as low, with the height their
/// keyboard takes.
const List<({Size window, double keyboard})> _phones =
    <({Size window, double keyboard})>[
  (window: Size(915, 411), keyboard: 261),
  (window: Size(844, 390), keyboard: 220),
  (window: Size(640, 360), keyboard: 200),
  (window: Size(1024, 580), keyboard: 300),
];

void main() {
  setUpAll(Harness.loadAppFont);

  final TestVariant<TargetPlatform> onAPhone =
      TargetPlatformVariant.only(TargetPlatform.android);
  final Finder messageField = find.descendant(
      of: find.byType(ChatWidget), matching: find.byType(EditableText));
  late Harness harness;
  final FakeContact alice =
      FakeContact(id: 'peer-alice', contactNickname: 'Alice');

  Future<void> pumpPhone(WidgetTester tester, Size window) async {
    setCanvasSize(tester, window);
    tester.view.padding = const FakeViewPadding(top: 24);
    await pumpApp(tester, harness);
  }

  Future<void> openKeyboard(WidgetTester tester, double height) async {
    tester.view.viewInsets = FakeViewPadding(bottom: height);
    await tester.pumpAndSettle();
  }

  setUp(() async {
    harness = await Harness.create();
    harness.addContact(alice);
    for (int i = 1; i <= 6; i++) {
      harness.addContact(
          FakeContact(id: 'peer-$i', contactNickname: 'Contact $i'));
    }
  });

  for (final (:Size window, :double keyboard) in _phones) {
    final String size = '${window.width.toInt()}x${window.height.toInt()}';

    testWidgets('every slider and button of a call is in view at $size',
        (WidgetTester tester) async {
      harness.startCallWith(alice);
      await pumpPhone(tester, window);

      final ScrollableState sliders = tester.state(find.descendant(
          of: find.byType(CallControls), matching: find.byType(Scrollable)));
      expect(sliders.position.maxScrollExtent, 0);
      expect(find.byType(TpSlider).hitTestable(), findsNWidgets(3));
      expect(find.bySemanticsLabel('Settings').hitTestable(), findsOneWidget);
      expect(tester.getRect(find.byType(ContactsList)).right,
          lessThan(tester.getRect(find.byType(CallControls)).left),
          reason: 'the contacts are beside the controls');
    }, variant: onAPhone);

    testWidgets('the chat can be read and written above the keyboard at $size',
        (WidgetTester tester) async {
      harness.startCallWith(alice);
      await pumpPhone(tester, window);
      await tester.tap(find.bySemanticsLabel('Chat'));
      await tester.pumpAndSettle();
      final ChatStateController chat =
          tester.element(find.byType(ChatWidget)).read<ChatStateController>();
      chat.messageReceived(receivedChat(text: 'Are you on the train?'));
      await openKeyboard(tester, keyboard);

      expect(find.text('Are you on the train?').hitTestable(), findsOneWidget);
      expect(messageField.hitTestable(), findsOneWidget);
      expect(tester.getRect(messageField).bottom,
          lessThanOrEqualTo(window.height - keyboard));

      await chat.addAttachment(
          'minutes.pdf', () => Stream<List<int>>.value(<int>[1]),
          generation: chat.callGeneration);
      await tester.pumpAndSettle();
      expect(
          find.bySemanticsLabel('Remove attachment minutes.pdf').hitTestable(),
          findsOneWidget);
    }, variant: onAPhone);

    testWidgets('a contact can be added above the keyboard at $size',
        (WidgetTester tester) async {
      await pumpPhone(tester, window);
      final Rect contacts = tester.getRect(find.byType(ContactsList));
      await tester.tap(find.bySemanticsLabel('Add contact or room'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Contact'));
      await tester.pumpAndSettle();
      await tester.tap(textFieldLabelled('Peer ID'));
      await tester.pumpAndSettle();
      await openKeyboard(tester, keyboard);

      expect(tester.getRect(find.byType(ContactsList)), contacts,
          reason: 'the page behind the dialog stays as it was');
      final Rect focused = tester.getRect(find.descendant(
          of: textFieldLabelled('Peer ID'),
          matching: find.byType(EditableText),
          matchRoot: true));
      final Rect dialog = tester.getRect(find
          .descendant(
              of: find.byType(TpDialog), matching: find.byType(TpSurface))
          .first);
      expect(dialog.bottom, lessThanOrEqualTo(window.height - keyboard));
      expect(focused.bottom, lessThanOrEqualTo(dialog.bottom),
          reason: 'the field that had the focus follows the keyboard');
      for (final String label in <String>['Nickname', 'Peer ID']) {
        final Finder field = textFieldLabelled(label);
        await tester.showKeyboard(field);
        await tester.pumpAndSettle();
        final Rect caretLine = tester.getRect(find.descendant(
            of: field, matching: find.byType(EditableText), matchRoot: true));
        expect(caretLine.bottom, lessThanOrEqualTo(window.height - keyboard),
            reason: label);
      }
      final Finder add = buttonOf(find.text('Add Contact').last);
      await tester.ensureVisible(add);
      await tester.pumpAndSettle();
      expect(tester.getRect(add).bottom,
          lessThanOrEqualTo(window.height - keyboard));
    }, variant: onAPhone);

    testWidgets('twice the text size fits at $size',
        (WidgetTester tester) async {
      tester.platformDispatcher.textScaleFactorTestValue = 2;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      harness.stateController
        ..setSessionManager(ManagerState.failed)
        ..updateSession((
          alice.peerId(),
          const SessionStatus.connected(
              relayed: true, remoteAddress: 'usw1-1.relay.example')
        ));
      harness.startCallWith(alice);
      await pumpPhone(tester, window);

      final RenderParagraph timer =
          tester.renderObject(find.textContaining('00:00:0'));
      expect(timer.size.height,
          greaterThanOrEqualTo(timer.getMaxIntrinsicHeight(double.infinity)),
          reason: 'the time of the call is cut off');
    }, variant: onAPhone);
  }

  testWidgets('the smallest phone scrolls the sliders and types above them',
      (WidgetTester tester) async {
    harness.startCallWith(alice);
    await pumpPhone(tester, const Size(533, 320));
    expect(find.byType(TpSlider).hitTestable(), findsAtLeastNWidgets(2));
    expect(find.bySemanticsLabel('Settings').hitTestable(), findsOneWidget);

    await tester.tap(find.bySemanticsLabel('Chat'));
    await tester.pumpAndSettle();
    await openKeyboard(tester, 170);
    expect(messageField.hitTestable(), findsOneWidget);
  }, variant: onAPhone);

  testWidgets('the session manager gives its name up before the heading is cut',
      (WidgetTester tester) async {
    tester.platformDispatcher.textScaleFactorTestValue = 2;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    harness.stateController.setSessionManager(ManagerState.active);
    await pumpPhone(tester, const Size(915, 411));

    final RenderParagraph heading = tester.renderObject(find.text('Contacts'));
    expect(heading.didExceedMaxLines, isFalse);
    expect(heading.size.width,
        greaterThanOrEqualTo(heading.getMaxIntrinsicWidth(double.infinity)));
    expect(find.text('Session Manager'), findsNothing);
  }, variant: onAPhone);

  testWidgets('the contacts fill their column with rows of the usual height',
      (WidgetTester tester) async {
    await pumpPhone(tester, const Size(915, 411));

    final Iterable<double> heights = tester
        .renderObjectList<RenderBox>(find.byType(ContactWidget).hitTestable())
        .map((RenderBox row) => row.size.height);
    expect(heights, hasLength(5));
    expect(heights, everyElement(inInclusiveRange(minRowHeight, 70)));
  }, variant: onAPhone);

  group('the keyboard of the chat closes and keeps the draft', () {
    late ChatStateController chat;

    Future<void> type(WidgetTester tester) async {
      harness.startCallWith(alice);
      await pumpPhone(tester, const Size(844, 390));
      await tester.tap(find.bySemanticsLabel('Chat'));
      await tester.pumpAndSettle();
      chat =
          tester.element(find.byType(ChatWidget)).read<ChatStateController>();
      await tester.enterText(messageField, 'On my way');
      await openKeyboard(tester, 220);
      expect(tester.testTextInput.isVisible, isTrue);
    }

    void expectClosed(WidgetTester tester) {
      expect(tester.testTextInput.isVisible, isFalse);
      expect(chat.messageInput.text, 'On my way');
      expect(harness.telepathy.sentChats, isEmpty);
    }

    testWidgets('with a tap beside the field', (WidgetTester tester) async {
      await type(tester);
      await tester.tapAt(
          tester.getTopLeft(find.byType(ChatWidget)) + const Offset(40, 10));
      await tester.pump();
      expectClosed(tester);
    }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));

    testWidgets('with a drag over the messages', (WidgetTester tester) async {
      await type(tester);
      for (int i = 0; i < 12; i++) {
        chat.messageReceived(receivedChat(text: 'Message $i'));
      }
      await tester.pumpAndSettle();
      await tester.drag(find.text('Message 11'), const Offset(0, 60));
      await tester.pump();
      expectClosed(tester);
    }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));
  });

  testWidgets('the room is as tall as the panel beside it',
      (WidgetTester tester) async {
    final Room room = Room(
        id: 'retro',
        nickname: 'Friday Retro',
        peerIds: <String>[alice.peerId()]);
    harness.addRoom(room);
    harness.stateController
      ..setPendingRoom(room)
      ..promotePendingCall();
    await pumpPhone(tester, const Size(915, 411));

    final Rect details = tester.getRect(find.byType(RoomDetailsWidget));
    final Rect panel = tester.getRect(find.byType(HomeTabView));
    expect((details.top, details.bottom), (panel.top, panel.bottom));
  }, variant: onAPhone);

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
      }, variant: onAPhone);
    }
  }

  testWidgets('turning the phone keeps the chat open',
      (WidgetTester tester) async {
    harness.startCallWith(alice);
    await pumpPhone(tester, const Size(411, 915));
    await tester.tap(find.bySemanticsLabel('Chat'));
    await tester.pumpAndSettle();
    expect(messageField.hitTestable(), findsOneWidget);

    tester.view.physicalSize = const Size(915, 411);
    await tester.pumpAndSettle();

    expect(messageField.hitTestable(), findsOneWidget);
  }, variant: onAPhone);

  testWidgets('a low desktop window has room for the sliders too',
      (WidgetTester tester) async {
    setCanvasSize(tester, const Size(1280, 500));
    await pumpApp(tester, harness);

    expect(find.byType(TpSlider).hitTestable(), findsNWidgets(3));
  });
}
