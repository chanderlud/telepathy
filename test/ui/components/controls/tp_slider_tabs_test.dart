import 'package:flutter/foundation.dart';
import 'package:flutter/semantics.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/components/tp_icon.dart';
import 'package:telepathy/ui/components/controls/tp_slider.dart';
import 'package:telepathy/ui/components/controls/tp_tabs.dart';
import 'package:telepathy/ui/shell/tp_page_route.dart';
import 'package:telepathy/ui/shell/tp_scroll_behavior.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

import '../../support.dart';

/// An output-volume slider like the call controls: -15..15 dB.
class _VolumeHarness extends StatefulWidget {
  const _VolumeHarness({this.divisions, this.enabled = true});

  final int? divisions;
  final bool enabled;

  @override
  State<_VolumeHarness> createState() => _VolumeHarnessState();
}

class _VolumeHarnessState extends State<_VolumeHarness> {
  double value = 0;
  final List<String> events = <String>[];

  @override
  Widget build(BuildContext context) {
    return Center(
      child: SizedBox(
        width: 300,
        child: TpSlider(
          value: value,
          min: -15,
          max: 15,
          divisions: widget.divisions,
          label: '${value.toStringAsFixed(1)} dB',
          semanticLabel: 'Output volume',
          onChangeStart: (double v) =>
              events.add('start ${v.toStringAsFixed(1)}'),
          onChangeEnd: (double v) => events.add('end ${v.toStringAsFixed(1)}'),
          onChanged:
              widget.enabled ? (double v) => setState(() => value = v) : null,
        ),
      ),
    );
  }
}

_VolumeHarnessState _state(WidgetTester tester) =>
    tester.state<_VolumeHarnessState>(find.byType(_VolumeHarness));

void main() {
  group('TpSlider', () {
    testWidgets('tap seeks to the pointer and reports start and end',
        (WidgetTester tester) async {
      await tester.pumpWidget(tpTestApp(home: const _VolumeHarness()));
      final Rect track = tester.getRect(find.byType(TpSlider));
      await tester.tapAt(track.centerLeft + Offset(track.width * 0.25, 0));
      await tester.pump();
      expect(_state(tester).value, closeTo(-7.5, 0.01));
      expect(_state(tester).events, <String>['start 0.0', 'end -7.5']);
    });

    testWidgets('the value stands right above the thumb while it is dragged',
        (WidgetTester tester) async {
      await tester.pumpWidget(tpTestApp(home: const _VolumeHarness()));
      final Rect track = tester.getRect(find.byType(TpSlider));
      final TestGesture drag = await tester.startGesture(track.center);
      await drag.moveBy(const Offset(40, 0));
      await tester.pump();
      for (final double x in <double>[track.width * 0.25, track.width * 0.8]) {
        await drag.moveTo(track.centerLeft + Offset(x, 0));
        await tester.pump();

        final Rect bubble = tester.getRect(find
            .ancestor(
                of: find.text('${_state(tester).value.toStringAsFixed(1)} dB'),
                matching: find.byType(DecoratedBox))
            .first);
        expect(bubble.center.dx, closeTo(track.left + x, 0.5));
        expect(bubble.bottom,
            closeTo(track.center.dy - TpSlider.thumbSize / 2 - 6, 0.5));
      }
      await drag.up();
    });

    testWidgets('each key moves it by its own step, both ways',
        (WidgetTester tester) async {
      // Without divisions a step is 5% of 30 dB, and a page is four steps. With
      // 30 divisions a step is 1 dB, and a page is a fifth of them.
      for (final (int? divisions, double step, double page)
          in <(int?, double, double)>[
        (null, 1.5, 6),
        (30, 1, 6),
        (6, 5, 10),
      ]) {
        await tester.pumpWidget(const SizedBox());
        await tester
            .pumpWidget(tpTestApp(home: _VolumeHarness(divisions: divisions)));
        await tester.sendKeyEvent(LogicalKeyboardKey.tab);
        await tester.pump();
        for (final (LogicalKeyboardKey key, double change)
            in <(LogicalKeyboardKey, double)>[
          (LogicalKeyboardKey.arrowLeft, -step),
          (LogicalKeyboardKey.arrowRight, step),
          (LogicalKeyboardKey.arrowDown, -step),
          (LogicalKeyboardKey.arrowUp, step),
          (LogicalKeyboardKey.pageDown, -page),
          (LogicalKeyboardKey.pageUp, page),
        ]) {
          final double before = _state(tester).value;
          await tester.sendKeyEvent(key);
          await tester.pump();
          expect(_state(tester).value - before, closeTo(change, 0.001),
              reason: '${key.keyLabel} with $divisions divisions');
        }
        await tester.sendKeyEvent(LogicalKeyboardKey.home);
        await tester.pump();
        expect(_state(tester).value, -15);
        await tester.sendKeyEvent(LogicalKeyboardKey.end);
        await tester.pump();
        expect(_state(tester).value, 15);
      }
    });

    testWidgets('drag follows the pointer, clamps, and shows the label',
        (WidgetTester tester) async {
      await tester.pumpWidget(tpTestApp(home: const _VolumeHarness()));
      final Rect track = tester.getRect(find.byType(TpSlider));
      final TestGesture drag = await tester.startGesture(track.center);
      await drag.moveBy(const Offset(30, 0));
      await drag.moveBy(const Offset(45, 0));
      await tester.pump();
      expect(_state(tester).value, closeTo(7.5, 0.2));
      expect(find.text('${_state(tester).value.toStringAsFixed(1)} dB'),
          findsOneWidget,
          reason: 'value bubble is visible while dragging');

      await drag.moveBy(const Offset(1000, 0));
      await tester.pump();
      expect(_state(tester).value, 15);
      await drag.up();
      await tester.pump();
      expect(find.text('15.0 dB'), findsNothing,
          reason: 'bubble hides when the drag ends');
      expect(_state(tester).events.first, 'start 0.0');
      expect(_state(tester).events.last, 'end 15.0');
    });

    testWidgets('divisions snap drags and key steps',
        (WidgetTester tester) async {
      await tester
          .pumpWidget(tpTestApp(home: const _VolumeHarness(divisions: 6)));
      final Rect track = tester.getRect(find.byType(TpSlider));
      await tester.tapAt(track.centerLeft + Offset(track.width * 0.40, 0));
      await tester.pump();
      expect(_state(tester).value, -5, reason: '0.40 snaps to 2/6');

      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pump();
      expect(_state(tester).value, 0);
      await tester.sendKeyEvent(LogicalKeyboardKey.end);
      await tester.pump();
      expect(_state(tester).value, 15);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pump();
      expect(_state(tester).value, 15, reason: 'stays at the maximum');
      await tester.sendKeyEvent(LogicalKeyboardKey.home);
      await tester.pump();
      expect(_state(tester).value, -15);
    });

    testWidgets('continuous keyboard steps are 5% and pages 20%',
        (WidgetTester tester) async {
      await tester.pumpWidget(tpTestApp(home: const _VolumeHarness()));
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
      await tester.pump();
      expect(_state(tester).value, closeTo(1.5, 0.001));
      await tester.sendKeyEvent(LogicalKeyboardKey.pageDown);
      await tester.pump();
      expect(_state(tester).value, closeTo(-4.5, 0.001));
    });

    testWidgets('disabled ignores input and says so',
        (WidgetTester tester) async {
      final SemanticsHandle handle = tester.ensureSemantics();
      await tester
          .pumpWidget(tpTestApp(home: const _VolumeHarness(enabled: false)));
      final Rect track = tester.getRect(find.byType(TpSlider));
      await tester.tapAt(track.centerRight - const Offset(2, 0));
      await tester.dragFrom(track.center, const Offset(-100, 0));
      await tester.pump();
      expect(_state(tester).value, 0);
      expect(_state(tester).events, isEmpty);
      expect(tester.getSemantics(find.byType(TpSlider)),
          isSemantics(isSlider: true, hasEnabledState: true, isEnabled: false));
      handle.dispose();
    });

    testWidgets('exposes slider semantics with values',
        (WidgetTester tester) async {
      final SemanticsHandle handle = tester.ensureSemantics();
      await tester.pumpWidget(tpTestApp(home: const _VolumeHarness()));
      expect(
        tester.getSemantics(find.byType(TpSlider)),
        matchesSemantics(
          label: 'Output volume',
          value: '0.0 dB',
          increasedValue: '55%',
          decreasedValue: '45%',
          isSlider: true,
          isFocusable: true,
          hasEnabledState: true,
          isEnabled: true,
          hasIncreaseAction: true,
          hasDecreaseAction: true,
          hasFocusAction: true,
        ),
      );
      final SemanticsNode node = tester.getSemantics(find.byType(TpSlider));
      node.owner!.performAction(node.id, SemanticsAction.increase);
      await tester.pump();
      expect(_state(tester).value, closeTo(1.5, 0.001));
      handle.dispose();
    });
  });

  group('TpTabs', () {
    Widget tabs(List<int> changes) => SizedBox(
          height: 400,
          child: TpTabs(
            tabs: const <TpTab>[
              TpTab(icon: TpIcons.phone, label: 'Call'),
              TpTab(icon: TpIcons.chat, label: 'Chat'),
            ],
            onChanged: changes.add,
            children: const <Widget>[
              Center(child: Text('Call controls')),
              Center(child: Text('Chat with Ada')),
            ],
          ),
        );

    testWidgets('tapping a tab shows its page', (WidgetTester tester) async {
      final List<int> changes = <int>[];
      await tester.pumpWidget(tpTestApp(home: tabs(changes)));
      expect(find.text('Call controls'), findsOneWidget);

      await tester.tap(find.bySemanticsLabel('Chat'));
      await tester.pumpAndSettle();
      expect(find.text('Chat with Ada'), findsOneWidget);
      expect(find.text('Call controls'), findsNothing);
      expect(changes, <int>[1]);
    });

    testWidgets('swiping changes the tab', (WidgetTester tester) async {
      final List<int> changes = <int>[];
      await tester.pumpWidget(tpTestApp(home: tabs(changes)));
      await tester.fling(
          find.text('Call controls'), const Offset(-400, 0), 1000);
      await tester.pumpAndSettle();
      expect(find.text('Chat with Ada'), findsOneWidget);
      expect(changes, <int>[1]);
    });

    testWidgets('arrow keys move between focused tabs',
        (WidgetTester tester) async {
      final List<int> changes = <int>[];
      await tester.pumpWidget(tpTestApp(home: tabs(changes)));
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pumpAndSettle();
      expect(find.text('Chat with Ada'), findsOneWidget);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pumpAndSettle();
      expect(find.text('Chat with Ada'), findsOneWidget,
          reason: 'no tab past the last');
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
      await tester.pumpAndSettle();
      expect(find.text('Call controls'), findsOneWidget);
      expect(changes, <int>[1, 0]);
    });

    testWidgets('marks the selected tab', (WidgetTester tester) async {
      final SemanticsHandle handle = tester.ensureSemantics();
      await tester.pumpWidget(tpTestApp(home: tabs(<int>[])));
      expect(tester.getSemantics(find.bySemanticsLabel('Call')),
          isSemantics(isSelected: true));
      expect(tester.getSemantics(find.bySemanticsLabel('Chat')),
          isSemantics(isSelected: false));
      handle.dispose();
    });
  });

  testWidgets('scroll behavior adds a desktop scrollbar and no glow',
      (WidgetTester tester) async {
    for (final (TargetPlatform platform, bool scrollbar)
        in <(TargetPlatform, bool)>[
      (TargetPlatform.linux, true),
      (TargetPlatform.windows, true),
      (TargetPlatform.android, false),
    ]) {
      debugDefaultTargetPlatformOverride = platform;
      await tester.pumpWidget(tpTestApp(
        home: ScrollConfiguration(
          behavior: const TpScrollBehavior(),
          child: ListView(children: <Widget>[
            for (int i = 0; i < 50; i++) Text('Log line $i'),
          ]),
        ),
      ));
      expect(
          find.byType(RawScrollbar), scrollbar ? findsOneWidget : findsNothing,
          reason: platform.name);
      expect(find.byType(GlowingOverscrollIndicator), findsNothing);
      expect(find.byType(StretchingOverscrollIndicator), findsNothing);
      debugDefaultTargetPlatformOverride = null;
    }
  });

  testWidgets('page route fades and rises in on the app background',
      (WidgetTester tester) async {
    final GlobalKey<NavigatorState> nav = GlobalKey<NavigatorState>();
    await tester.pumpWidget(tpTestApp(
      home: Navigator(
        key: nav,
        onGenerateRoute: (_) => TpPageRoute<void>(
            builder: (_) => const Center(child: Text('Home'))),
      ),
    ));
    await tester.pumpAndSettle();
    nav.currentState!
        .push(TpPageRoute<void>(builder: (_) => const Text('Settings')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 100));
    final double midOpacity = tester
        .widget<FadeTransition>(find
            .ancestor(
                of: find.text('Settings'),
                matching: find.byType(FadeTransition))
            .first)
        .opacity
        .value;
    expect(midOpacity, inExclusiveRange(0.0, 1.0));
    await tester.pump(const Duration(milliseconds: 120));
    expect(find.text('Home'), findsNothing, reason: 'the page is opaque');
    final ColoredBox page = tester.widget<ColoredBox>(find
        .ancestor(of: find.text('Settings'), matching: find.byType(ColoredBox))
        .first);
    expect(page.color, TpThemeData.dark().colors.bgApp);
  });
}
