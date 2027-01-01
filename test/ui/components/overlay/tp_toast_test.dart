import 'package:flutter/semantics.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../support/app_shell_harness.dart';
import '../../support.dart';

class _Trigger extends StatelessWidget {
  const _Trigger({required this.onShow});

  final void Function(BuildContext context) onShow;

  @override
  Widget build(BuildContext context) {
    return Center(
      child: TpPressable(
        onPressed: () => onShow(context),
        child: const Text('Copy peer ID'),
      ),
    );
  }
}

/// Records accessibility announcements sent to the engine.
List<String> _recordAnnouncements(WidgetTester tester) {
  final List<String> messages = <String>[];
  tester.binding.defaultBinaryMessenger.setMockDecodedMessageHandler<dynamic>(
    SystemChannels.accessibility,
    (dynamic message) async {
      final Map<dynamic, dynamic> map = message as Map<dynamic, dynamic>;
      if (map['type'] == 'announce') {
        messages
            .add((map['data'] as Map<dynamic, dynamic>)['message'] as String);
      }
      return null;
    },
  );
  addTearDown(() => tester.binding.defaultBinaryMessenger
      .setMockDecodedMessageHandler<dynamic>(
          SystemChannels.accessibility, null));
  return messages;
}

void main() {
  setUpAll(loadNunito);

  testWidgets('a screen reader finds the message, which is no button',
      (WidgetTester tester) async {
    await tester.pumpWidget(tpTestApp(
      toastHost: true,
      home: _Trigger(
          onShow: (BuildContext c) => TpToast.show(c, 'Peer ID copied')),
    ));
    await tester.tap(find.text('Copy peer ID'));
    await tester.pumpAndSettle();

    final SemanticsNode message =
        tester.getSemantics(find.bySemanticsLabel('Peer ID copied'));
    expect(message.flagsCollection.isButton, isFalse);
    expect(message.parent!.flagsCollection.isLiveRegion, isTrue);
    await tester.pump(const Duration(seconds: 3));
    await tester.pumpAndSettle();
  });

  testWidgets('shows, announces, and hides after its duration',
      (WidgetTester tester) async {
    final List<String> announced = _recordAnnouncements(tester);
    await tester.pumpWidget(tpTestApp(
      toastHost: true,
      home: _Trigger(
        onShow: (BuildContext c) => TpToast.show(c, 'Peer ID copied 📋',
            duration: const Duration(seconds: 1)),
      ),
    ));

    await tester.tap(find.text('Copy peer ID'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 200));
    expect(find.text('Peer ID copied 📋'), findsOneWidget);
    expect(announced, <String>['Peer ID copied 📋']);

    await tester.pump(const Duration(milliseconds: 900));
    expect(find.text('Peer ID copied 📋'), findsOneWidget);
    await tester.pump(const Duration(milliseconds: 200));
    await tester.pumpAndSettle();
    expect(find.text('Peer ID copied 📋'), findsNothing);
  });

  testWidgets('queues toasts and shows them one at a time',
      (WidgetTester tester) async {
    await tester.pumpWidget(tpTestApp(
      toastHost: true,
      home: _Trigger(onShow: (BuildContext c) {
        TpToast.show(c, 'Profile saved', duration: const Duration(seconds: 1));
        TpToast.show(c, 'Room link copied',
            duration: const Duration(seconds: 1));
      }),
    ));

    await tester.tap(find.text('Copy peer ID'));
    await tester.pump(const Duration(milliseconds: 200));
    expect(find.text('Profile saved'), findsOneWidget);
    expect(find.text('Room link copied'), findsNothing);

    await tester.pump(const Duration(milliseconds: 1000));
    await tester.pump(const Duration(milliseconds: 200));
    await tester.pump(const Duration(milliseconds: 200));
    expect(find.text('Profile saved'), findsNothing);
    expect(find.text('Room link copied'), findsOneWidget);

    await tester.pump(const Duration(seconds: 2));
    await tester.pumpAndSettle();
    expect(find.text('Room link copied'), findsNothing);
  });

  testWidgets('keeps the toast above the keyboard and bottom safe area',
      (WidgetTester tester) async {
    const Size screen = Size(400, 800);
    const String message = 'Peer ID copied';
    await pumpInShell(
      tester,
      _Trigger(onShow: (BuildContext c) => TpToast.show(c, message)),
      size: screen,
    );
    tester.view.viewPadding = const FakeViewPadding(bottom: 34);
    tester.view.viewInsets = const FakeViewPadding(bottom: 300);
    await tester.pump();
    await tester.tap(find.text('Copy peer ID'));
    await tester.pumpAndSettle();

    final Finder toast = find.widgetWithText(TpPressable, message);
    expect(tester.getRect(toast).bottom, screen.height - 300 - 24);

    tester.view.viewInsets = const FakeViewPadding(bottom: 12);
    await tester.pump();
    expect(tester.getRect(toast).bottom, screen.height - 34 - 24);

    tester.view.resetViewInsets();
    tester.view.resetViewPadding();
    await tester.pump();
    expect(tester.getRect(toast).bottom, screen.height - 24);
    await tester.tap(toast);
    await tester.pumpAndSettle();
  });

  testWidgets('tapping a toast dismisses it early',
      (WidgetTester tester) async {
    await tester.pumpWidget(tpTestApp(
      toastHost: true,
      home: _Trigger(
          onShow: (BuildContext c) => TpToast.show(c, 'Could not reach relay',
              tone: TpToastTone.danger, duration: const Duration(seconds: 30))),
    ));
    await tester.tap(find.text('Copy peer ID'));
    await tester.pumpAndSettle(const Duration(milliseconds: 50));
    expect(find.text('Could not reach relay'), findsOneWidget);

    await tester.tap(find.text('Could not reach relay'));
    await tester.pumpAndSettle();
    expect(find.text('Could not reach relay'), findsNothing);
  });

  testWidgets('danger and success tones show a status dot, neutral does not',
      (WidgetTester tester) async {
    Iterable<Color?> dots() => tester
        .widgetList<Container>(find.byType(Container))
        .map((Container c) => c.decoration)
        .whereType<BoxDecoration>()
        .where((BoxDecoration d) => d.shape == BoxShape.circle)
        .map((BoxDecoration d) => d.color);

    final TpThemeData theme = TpThemeData.dark();
    for (final (TpToastTone tone, Color? expected) in <(TpToastTone, Color?)>[
      (TpToastTone.neutral, null),
      (TpToastTone.success, theme.colors.success),
      (TpToastTone.danger, theme.colors.danger),
    ]) {
      await tester.pumpWidget(tpTestApp(
        toastHost: true,
        home: _Trigger(
            onShow: (BuildContext c) =>
                TpToast.show(c, 'Status update', tone: tone)),
      ));
      await tester.tap(find.text('Copy peer ID'));
      await tester.pump(const Duration(milliseconds: 200));
      expect(dots(), expected == null ? isEmpty : <Color?>[expected],
          reason: '$tone');
      await tester.pumpAndSettle(const Duration(seconds: 3));
      await tester.pumpWidget(const SizedBox());
    }
  });

  testWidgets('falls back to the root overlay when no host is installed',
      (WidgetTester tester) async {
    final List<String> announced = _recordAnnouncements(tester);
    await tester.pumpWidget(tpTestApp(
      home: _Trigger(
          onShow: (BuildContext c) =>
              TpToast.show(c, 'Copied', duration: const Duration(seconds: 1))),
    ));
    await tester.tap(find.text('Copy peer ID'));
    await tester.pump(const Duration(milliseconds: 200));
    expect(find.text('Copied'), findsOneWidget);
    expect(announced, <String>['Copied']);

    await tester.pump(const Duration(seconds: 1));
    await tester.pumpAndSettle();
    expect(find.text('Copied'), findsNothing);
  });

  testWidgets('long messages wrap within the toast width',
      (WidgetTester tester) async {
    await tester.binding.setSurfaceSize(const Size(1280, 800));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    const String message =
        'Could not export the profile because the destination folder is read-only. Choose another folder and try again.';
    await tester.pumpWidget(tpTestApp(
      toastHost: true,
      home: _Trigger(onShow: (BuildContext c) => TpToast.show(c, message)),
    ));
    await tester.tap(find.text('Copy peer ID'));
    await tester.pump(const Duration(milliseconds: 200));
    final Size size = tester.getSize(find.text(message));
    expect(size.width, lessThanOrEqualTo(480));
    expect(size.height, greaterThan(20), reason: 'message should wrap');
    expect(tester.takeException(), isNull);
    await tester.pumpAndSettle(const Duration(seconds: 3));
  });
}
