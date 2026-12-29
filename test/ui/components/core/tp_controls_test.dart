import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../support.dart';

Future<TestGesture> _hover(WidgetTester tester, Finder target) async {
  final TestGesture mouse =
      await tester.createGesture(kind: PointerDeviceKind.mouse);
  await mouse.addPointer(location: Offset.zero);
  addTearDown(mouse.removePointer);
  await mouse.moveTo(tester.getCenter(target));
  await tester.pump();
  return mouse;
}

void main() {
  group('TpButton', () {
    testWidgets('tap, Enter, and Space all activate it',
        (WidgetTester tester) async {
      int presses = 0;
      final FocusNode focus = FocusNode();
      addTearDown(focus.dispose);
      await tester.pumpWidget(tpTestApp(
        home: Center(
          child: TpButton(
              label: 'Save profile',
              focusNode: focus,
              onPressed: () => presses++),
        ),
      ));

      await tester.tap(find.text('Save profile'));
      expect(presses, 1);

      focus.requestFocus();
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyEvent(LogicalKeyboardKey.space);
      expect(presses, 3);
    });

    testWidgets('a fixed label box grows for a label that large text wraps',
        (WidgetTester tester) async {
      tester.platformDispatcher.textScaleFactorTestValue = 2.0;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      await tester.pumpWidget(tpTestApp(
        home: Center(
          child: TpButton(
              label: 'Revert primary color to default',
              width: 200,
              height: 25,
              onPressed: () {}),
        ),
      ));

      final RenderParagraph label = tester.renderObject<RenderParagraph>(
          find.text('Revert primary color to default'));
      expect(label.size.width, 200);
      expect(label.size.height,
          greaterThanOrEqualTo(label.getMaxIntrinsicHeight(200) - 0.01),
          reason: 'the label is cut off below its first line');
      expect(tester.getSize(find.byType(TpButton)).height,
          greaterThanOrEqualTo(label.size.height));
    });

    testWidgets('disabled ignores input and reports it to assistive tech',
        (WidgetTester tester) async {
      final SemanticsHandle handle = tester.ensureSemantics();
      await tester.pumpWidget(tpTestApp(
        home:
            const Center(child: TpButton(label: 'Leave room', onPressed: null)),
      ));
      await tester.tap(find.text('Leave room'), warnIfMissed: false);
      expect(
        tester.getSemantics(find.text('Leave room')),
        matchesSemantics(
            label: 'Leave room', isButton: true, hasEnabledState: true),
      );
      // Disabled buttons stay readable: neutral fill and a muted label.
      final TpThemeData theme = TpThemeData.dark();
      expect(tester.widget<Text>(find.text('Leave room')).style!.color,
          theme.colors.textMuted);
      expect(
        (tester
                .widget<DecoratedBox>(find
                    .ancestor(
                        of: find.text('Leave room'),
                        matching: find.byType(DecoratedBox))
                    .first)
                .decoration as BoxDecoration)
            .color,
        theme.colors.bgRaised,
      );
      handle.dispose();
    });

    testWidgets('primary fill moves to accentHover on hover',
        (WidgetTester tester) async {
      final TpThemeData theme =
          TpThemeData.dark(accent: const Color(0xFF0E9F6E));
      await tester.pumpWidget(tpTestApp(
        theme: theme,
        home: Center(child: TpButton(label: 'Call', onPressed: () {})),
      ));
      Color? fill() => (tester
              .widget<DecoratedBox>(find
                  .ancestor(
                      of: find.text('Call'),
                      matching: find.byType(DecoratedBox))
                  .first)
              .decoration as BoxDecoration)
          .color;
      expect(fill(), theme.colors.accent);
      await _hover(tester, find.text('Call'));
      expect(fill(), theme.colors.accentHover);
    });

    testWidgets('ghost uses accent text and danger uses the danger fill',
        (WidgetTester tester) async {
      final TpThemeData theme = TpThemeData.dark();
      await tester.pumpWidget(tpTestApp(
        home: Column(children: <Widget>[
          TpButton(
              label: 'Later', variant: TpButtonVariant.ghost, onPressed: () {}),
          TpButton(
              label: 'Delete',
              variant: TpButtonVariant.danger,
              onPressed: () {}),
        ]),
      ));
      expect(tester.widget<Text>(find.text('Later')).style!.color,
          theme.colors.accentText);
      final BoxDecoration danger = tester
          .widget<DecoratedBox>(find
              .ancestor(
                  of: find.text('Delete'), matching: find.byType(DecoratedBox))
              .first)
          .decoration as BoxDecoration;
      expect(danger.color, theme.colors.danger);
    });

    testWidgets('long and unicode labels lay out without overflow',
        (WidgetTester tester) async {
      await tester.binding.setSurfaceSize(const Size(400, 200));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.pumpWidget(tpTestApp(
        home: Center(
          child: SizedBox(
            width: 220,
            child: TpButton(
                label: 'Zurücksetzen und erneut verbinden', onPressed: () {}),
          ),
        ),
      ));
      expect(tester.takeException(), isNull);
      expect(
          tester.getSize(find.byType(TpButton)).width, lessThanOrEqualTo(220));
    });
  });

  group('TpIconButton', () {
    testWidgets('names itself from the tooltip and shows it on hover',
        (WidgetTester tester) async {
      final SemanticsHandle handle = tester.ensureSemantics();
      int presses = 0;
      await tester.pumpWidget(tpTestApp(
        home: Center(
          child: TpIconButton(
            icon: const TpIcon(TpIcons.copy),
            tooltip: 'Copy Peer ID',
            onPressed: () => presses++,
          ),
        ),
      ));
      expect(find.text('Copy Peer ID'), findsNothing);

      await _hover(tester, find.byType(TpIconButton));
      await tester.pump(const Duration(milliseconds: 300));
      expect(find.text('Copy Peer ID'), findsNothing,
          reason: 'tooltip waits 500 ms before showing');
      await tester.pump(const Duration(milliseconds: 300));
      await tester.pump(const Duration(milliseconds: 200));
      expect(find.text('Copy Peer ID'), findsOneWidget);

      await tester.tap(find.byType(TpIconButton));
      expect(presses, 1);
      expect(
        tester.getSemantics(find.byType(TpPressable)),
        matchesSemantics(
          tooltip: 'Copy Peer ID',
          isButton: true,
          hasEnabledState: true,
          isEnabled: true,
          isFocusable: true,
          hasTapAction: true,
          hasFocusAction: true,
        ),
      );
      handle.dispose();
    });

    testWidgets('keyboard focus shows the focus ring and the tooltip',
        (WidgetTester tester) async {
      await tester.pumpWidget(tpTestApp(
        home: Center(
          child: TpIconButton(
            icon: const TpIcon(TpIcons.trash),
            tooltip: 'Delete Profile',
            onPressed: () {},
          ),
        ),
      ));
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 200));
      expect(
          FocusManager.instance.highlightMode, FocusHighlightMode.traditional);
      expect(
        tester.widget<TpFocusRing>(find.byType(TpFocusRing)).visible,
        isTrue,
      );
      expect(find.text('Delete Profile'), findsOneWidget);
    });

    testWidgets('focus ring also shows while a mouse is connected',
        (WidgetTester tester) async {
      await tester.pumpWidget(tpTestApp(
        home: Center(
          child: TpIconButton(
            icon: const TpIcon(TpIcons.trash),
            semanticLabel: 'Delete',
            onPressed: () {},
          ),
        ),
      ));
      final TestGesture mouse =
          await tester.createGesture(kind: PointerDeviceKind.mouse);
      await mouse.addPointer(location: Offset.zero);
      addTearDown(mouse.removePointer);
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pump();
      expect(
          tester.widget<TpFocusRing>(find.byType(TpFocusRing)).visible, isTrue);
    });

    testWidgets('touch tap does not show the focus ring',
        (WidgetTester tester) async {
      await tester.pumpWidget(tpTestApp(
        home: Center(
          child: TpIconButton(
            icon: const TpIcon(TpIcons.trash),
            semanticLabel: 'Delete',
            onPressed: () {},
          ),
        ),
      ));
      await tester.tap(find.byType(TpIconButton));
      await tester.pump();
      expect(tester.widget<TpFocusRing>(find.byType(TpFocusRing)).visible,
          isFalse);
    });

    testWidgets('uses a click cursor only while enabled',
        (WidgetTester tester) async {
      Future<MouseCursor> cursorFor(VoidCallback? onPressed) async {
        await tester.pumpWidget(tpTestApp(
          home: Center(
            child: TpIconButton(
              icon: const TpIcon(TpIcons.settings),
              semanticLabel: 'Settings',
              onPressed: onPressed,
            ),
          ),
        ));
        final TestGesture mouse = await tester.createGesture(
            kind: PointerDeviceKind.mouse, pointer: 1);
        await mouse.addPointer(
            location: tester.getCenter(find.byType(TpIconButton)));
        await tester.pump();
        final MouseCursor cursor =
            RendererBinding.instance.mouseTracker.debugDeviceActiveCursor(1)!;
        await mouse.removePointer();
        return cursor;
      }

      expect(await cursorFor(() {}), SystemMouseCursors.click);
      expect(await cursorFor(null), SystemMouseCursors.basic);
    });

    testWidgets('pads to a 48 px target on touch platforms only',
        (WidgetTester tester) async {
      for (final (TargetPlatform platform, double expected)
          in <(TargetPlatform, double)>[
        (TargetPlatform.android, 48),
        (TargetPlatform.linux, 40),
      ]) {
        debugDefaultTargetPlatformOverride = platform;
        await tester.pumpWidget(tpTestApp(
          home: Center(
            child: TpIconButton(
              icon: const SizedBox.square(dimension: 24),
              semanticLabel: 'Add',
              onPressed: () {},
            ),
          ),
        ));
        expect(tester.getSize(find.byType(TpIconButton)),
            Size(expected, expected));
        debugDefaultTargetPlatformOverride = null;
      }
    });
  });

  group('TpSwitch', () {
    testWidgets('tap and Space toggle; disabled does not',
        (WidgetTester tester) async {
      final SemanticsHandle handle = tester.ensureSemantics();
      bool value = false;
      final FocusNode focus = FocusNode();
      addTearDown(focus.dispose);
      late StateSetter setOuter;
      bool enabled = true;
      await tester.pumpWidget(tpTestApp(
        home: Center(
          child: StatefulBuilder(builder: (BuildContext c, StateSetter set) {
            setOuter = set;
            return TpSwitch(
              value: value,
              focusNode: focus,
              semanticLabel: 'Automatic update checks',
              onChanged: enabled ? (bool v) => set(() => value = v) : null,
            );
          }),
        ),
      ));

      await tester.tap(find.byType(TpSwitch));
      await tester.pumpAndSettle();
      expect(value, isTrue);
      expect(
        tester.getSemantics(find.byType(TpSwitch)),
        matchesSemantics(
          label: 'Automatic update checks',
          hasToggledState: true,
          isToggled: true,
          hasEnabledState: true,
          isEnabled: true,
          isFocusable: true,
          hasTapAction: true,
          hasFocusAction: true,
        ),
      );

      focus.requestFocus();
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.space);
      await tester.pumpAndSettle();
      expect(value, isFalse);

      setOuter(() => enabled = false);
      await tester.pump();
      await tester.tap(find.byType(TpSwitch), warnIfMissed: false);
      await tester.pumpAndSettle();
      expect(value, isFalse);
      handle.dispose();
    });

    testWidgets('knob slides to the side matching the value',
        (WidgetTester tester) async {
      Future<double> knobX(bool v) async {
        await tester.pumpWidget(tpTestApp(
            home: Center(child: TpSwitch(value: v, onChanged: (_) {}))));
        await tester.pumpAndSettle();
        final Finder knob = find.descendant(
            of: find.byType(AnimatedAlign), matching: find.byType(Container));
        return tester.getCenter(knob).dx -
            tester.getCenter(find.byType(TpSwitch)).dx;
      }

      final double off = await knobX(false);
      final double on = await knobX(true);
      expect(off, lessThan(0));
      expect(on, greaterThan(0));
    });
  });
}
