import 'dart:ui' show PointerDeviceKind;

import 'package:flutter/gestures.dart' show kSecondaryButton;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../support/control_finders.dart';
import '../../pixels.dart';
import '../../support.dart';

final TpColors _colors = TpThemeData.dark().colors;

void main() {
  Future<void> show(WidgetTester tester, Widget control,
      {bool reduceMotion = false}) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(600, 400);
    addTearDown(tester.view.reset);
    if (reduceMotion) {
      tester.platformDispatcher.accessibilityFeaturesTestValue =
          const FakeAccessibilityFeatures(disableAnimations: true);
      addTearDown(
          tester.platformDispatcher.clearAccessibilityFeaturesTestValue);
    }
    await tester.pumpWidget(tpTestApp(home: Center(child: control)));
    await tester.pumpAndSettle();
  }

  Future<TestGesture> mouseAt(WidgetTester tester, Offset position) async {
    final TestGesture mouse =
        await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(location: position);
    addTearDown(mouse.removePointer);
    await tester.pumpAndSettle();
    return mouse;
  }

  group('a pressable', () {
    Widget pressable({
      VoidCallback? onPressed,
      VoidCallback? onLongPress,
      GestureTapDownCallback? onSecondaryTapDown,
      GestureTapUpCallback? onSecondaryTapUp,
      bool? selected,
    }) =>
        TpPressable(
          onPressed: onPressed,
          onLongPress: onLongPress,
          onSecondaryTapDown: onSecondaryTapDown,
          onSecondaryTapUp: onSecondaryTapUp,
          selected: selected,
          semanticLabel: 'Row',
          child: const SizedBox(width: 200, height: 60),
        );
    Color lit(Color overlay) => Color.alphaBlend(overlay, _colors.bgApp);

    testWidgets('shows hover and press, and drops both when it is disabled',
        (WidgetTester tester) async {
      await show(tester, pressable(onPressed: () {}));
      final Offset spot = tester.getCenter(find.byType(TpPressable));
      Future<Color> look() async => (await Pixels.of(tester)).at(spot);
      expect(await look(), looksLike(_colors.bgApp, tolerance: 1));

      final TestGesture mouse = await mouseAt(tester, spot);
      expect(await look(), looksLike(lit(_colors.hoverOverlay), tolerance: 1));
      await mouse.down(spot);
      await tester.pump(const Duration(milliseconds: 200));
      await tester.pumpAndSettle();
      expect(
          await look(), looksLike(lit(_colors.pressedOverlay), tolerance: 1));

      await show(tester, pressable());
      expect(await look(), looksLike(_colors.bgApp, tolerance: 1));
      await mouse.up();
      await show(tester, pressable(onPressed: () {}));
      expect(await look(), looksLike(_colors.bgApp, tolerance: 1),
          reason: 'the press ended while it was disabled');

      await mouse.moveTo(Offset.zero);
      await mouse.moveTo(spot);
      await tester.pumpAndSettle();
      expect(await look(), looksLike(lit(_colors.hoverOverlay), tolerance: 1));
      await mouse.moveTo(Offset.zero);
      await tester.pumpAndSettle();
      expect(await look(), looksLike(_colors.bgApp, tolerance: 1));
    });

    testWidgets('is enabled by any one of its actions',
        (WidgetTester tester) async {
      final List<String> log = <String>[];
      final Finder row = find.byType(TpPressable);

      await show(tester, pressable(onLongPress: () => log.add('long')));
      expect(semanticsLabelled('Row'), isEnabledControl(true));
      await tester.longPress(row);
      await show(tester,
          pressable(onSecondaryTapDown: (TapDownDetails _) => log.add('down')));
      expect(semanticsLabelled('Row'), isEnabledControl(true));
      await tester.tap(row, buttons: kSecondaryButton);
      await show(tester,
          pressable(onSecondaryTapUp: (TapUpDetails _) => log.add('up')));
      expect(semanticsLabelled('Row'), isEnabledControl(true));
      await tester.tap(row, buttons: kSecondaryButton);
      await tester.pumpAndSettle();
      expect(log, <String>['long', 'down', 'up']);

      await show(tester, pressable());
      expect(semanticsLabelled('Row'), isEnabledControl(false));
    });

    testWidgets('hides its focus ring while the user touches the screen',
        (WidgetTester tester) async {
      await show(tester, pressable(onPressed: () {}));
      final Rect box = tester.getRect(find.byType(TpPressable));
      final TpFocusStyle focus = TpThemeData.dark().focus;
      final Offset ring =
          box.topCenter - Offset(0, focus.gap + focus.width / 2);
      Future<Color> look() async => (await Pixels.of(tester)).at(ring);

      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pumpAndSettle();
      expect(await look(), looksLike(_colors.focusRing));
      await tester.tapAt(const Offset(5, 5));
      await tester.pumpAndSettle();
      expect(await look(), looksLike(_colors.bgApp));
      await tester.sendKeyEvent(LogicalKeyboardKey.shiftLeft);
      await tester.pumpAndSettle();
      expect(await look(), looksLike(_colors.focusRing));
    });
  });

  group('a slider', () {
    late List<String> events;
    late double value;

    Widget slider({bool enabled = true, int? divisions}) => StatefulBuilder(
          builder: (BuildContext context, StateSetter setState) => SizedBox(
            width: 300,
            child: TpSlider(
              value: value,
              divisions: divisions,
              semanticLabel: 'Volume',
              onChangeStart: (double v) =>
                  events.add('start ${v.toStringAsFixed(2)}'),
              onChangeEnd: (double v) =>
                  events.add('end ${v.toStringAsFixed(2)}'),
              onChanged: enabled
                  ? (double v) {
                      events.add('to ${v.toStringAsFixed(2)}');
                      setState(() => value = v);
                    }
                  : null,
            ),
          ),
        );

    setUp(() {
      events = <String>[];
      value = 0.5;
    });

    testWidgets('reports a key step like a drag, and nothing at its end',
        (WidgetTester tester) async {
      await show(tester, slider(divisions: 2));
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      expect(events, <String>['start 0.50', 'to 1.00', 'end 1.00']);
      await tester.pump();
      events.clear();

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      expect(events, <String>['start 1.00', 'end 1.00']);
      await tester.sendKeyEvent(LogicalKeyboardKey.home);
      await tester.pump();
      expect(value, 0);
      await tester.sendKeyEvent(LogicalKeyboardKey.end);
      await tester.pump();
      expect(value, 1);
    });

    testWidgets('does not report the value it already has',
        (WidgetTester tester) async {
      await show(tester, slider(divisions: 2));
      final Offset center = tester.getCenter(find.byType(TpSlider));
      await tester.tapAt(center);
      expect(events, <String>['start 0.50', 'end 0.50']);
      events.clear();

      final TestGesture drag = await tester.startGesture(center);
      await drag.moveBy(const Offset(25, 0));
      await drag.moveBy(const Offset(5, 0));
      await drag.up();
      expect(events, <String>['start 0.50', 'end 0.50'],
          reason: 'the drag stayed at the same step');
    });

    testWidgets('steps for a screen reader, unless it is disabled',
        (WidgetTester tester) async {
      final SemanticsHandle semantics = tester.ensureSemantics();
      await show(tester, slider());
      tester.semantics.increase(find.semantics.byLabel('Volume'));
      await tester.pump();
      expect(value, closeTo(0.55, 0.001));
      tester.semantics.decrease(find.semantics.byLabel('Volume'));
      await tester.pump();
      expect(value, closeTo(0.5, 0.001));

      await show(tester, slider(enabled: false));
      expect(
          semanticsLabelled('Volume'),
          isSemantics(
              hasEnabledState: true,
              isEnabled: false,
              hasIncreaseAction: false,
              hasDecreaseAction: false));
      semantics.dispose();
    });

    testWidgets('fades when disabled, and its halo leaves with the mouse',
        (WidgetTester tester) async {
      await show(tester, slider());
      final Offset thumb = tester.getCenter(find.byType(TpSlider));
      final Offset halo = thumb - const Offset(0, 14);
      final TestGesture mouse = await mouseAt(tester, thumb);
      expect((await Pixels.of(tester)).at(halo),
          looksLike(Color.alphaBlend(_colors.accentSoft, _colors.bgApp)));
      await mouse.moveTo(Offset.zero);
      await tester.pumpAndSettle();
      Pixels pixels = await Pixels.of(tester);
      expect(pixels.at(halo), looksLike(_colors.bgApp, tolerance: 2));
      expect(pixels.at(thumb), looksLike(_colors.accent));

      await show(tester, slider(enabled: false));
      await mouse.moveTo(thumb);
      await tester.pumpAndSettle();
      pixels = await Pixels.of(tester);
      expect(pixels.at(thumb),
          looksLike(Color.lerp(_colors.bgApp, _colors.accent, 0.4)!));
      expect(pixels.at(halo), looksLike(_colors.bgApp, tolerance: 2));
    });
  });

  group('tabs', () {
    late List<int> changes;

    Widget tabs() => SizedBox(
          width: 450,
          height: 200,
          child: TpTabs(
            onChanged: changes.add,
            tabs: const <TpTab>[
              TpTab(icon: TpIcons.copy, label: 'Contacts'),
              TpTab(icon: TpIcons.trash, label: 'Chat'),
              TpTab(icon: TpIcons.plus, label: 'Call'),
            ],
            children: const <Widget>[
              Text('first page'),
              Text('second page'),
              Text('third page'),
            ],
          ),
        );

    setUp(() => changes = <int>[]);

    testWidgets('one press of an arrow key moves one tab, up to the last',
        (WidgetTester tester) async {
      await show(tester, tabs());
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pumpAndSettle();
      Future<void> press(LogicalKeyboardKey key) async {
        await tester.sendKeyEvent(key);
        await tester.pumpAndSettle();
      }

      await press(LogicalKeyboardKey.arrowLeft);
      expect(changes, isEmpty, reason: 'there is no tab before the first');
      await press(LogicalKeyboardKey.arrowRight);
      expect(changes, <int>[1]);
      await press(LogicalKeyboardKey.arrowRight);
      await press(LogicalKeyboardKey.arrowRight);
      expect(changes.last, 2);
      expect(find.text('third page').hitTestable(), findsOneWidget);
      expect(tester.takeException(), isNull);
    });

    testWidgets('jump to the page when the system asks for less motion',
        (WidgetTester tester) async {
      await show(tester, tabs(), reduceMotion: true);
      await tester.tap(find.bySemanticsLabel('Call'));
      await tester.pump();
      expect(changes, <int>[2], reason: 'the page between is not passed');
      expect(find.text('third page').hitTestable(), findsOneWidget);
      expect(tester.hasRunningAnimations, isFalse);
    });

    testWidgets('slide to the page otherwise', (WidgetTester tester) async {
      await show(tester, tabs());
      await tester.tap(find.bySemanticsLabel('Chat'));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 30));
      expect(tester.getTopLeft(find.text('second page')).dx,
          greaterThan(tester.getTopLeft(find.byType(TpTabs)).dx));
      await tester.pumpAndSettle();
      expect(tester.getTopLeft(find.text('second page')).dx,
          tester.getTopLeft(find.byType(TpTabs)).dx);
    });
  });

  group('a switch', () {
    testWidgets('starts every drag anew', (WidgetTester tester) async {
      final List<bool> changes = <bool>[];
      bool on = false;
      await show(
        tester,
        StatefulBuilder(
          builder: (BuildContext context, StateSetter setState) => TpSwitch(
            value: on,
            onChanged: (bool value) {
              changes.add(value);
              setState(() => on = value);
            },
          ),
        ),
      );
      final Offset center = tester.getCenter(find.byType(TpSwitch));
      Future<void> drag(List<double> steps) async {
        final TestGesture touch = await tester.startGesture(center);
        for (final double step in steps) {
          await touch.moveBy(Offset(step, 0));
          await tester.pump();
        }
        await touch.up();
        await tester.pumpAndSettle();
      }

      await drag(<double>[20, 20]);
      expect(changes, <bool>[true]);
      await drag(<double>[20, 5]);
      expect(changes, <bool>[true], reason: 'it was already on');
      await drag(<double>[-20, -20]);
      expect(changes, <bool>[true, false]);
      await drag(<double>[30, 10, -40]);
      expect(changes, <bool>[true, false], reason: 'it came back');
    });

    testWidgets('fades when it is disabled, and is off then',
        (WidgetTester tester) async {
      Future<Color> track({required bool enabled}) async {
        await show(tester,
            TpSwitch(value: true, onChanged: enabled ? (bool _) {} : null));
        return (await Pixels.of(tester))
            .at(tester.getCenter(find.byType(TpSwitch)) - const Offset(12, 0));
      }

      expect(await track(enabled: true), looksLike(_colors.accent));
      expect(
          await track(enabled: false),
          looksLike(Color.lerp(_colors.bgApp,
              Color.alphaBlend(_colors.track, _colors.bgApp), 0.4)!));
    });
  });

  testWidgets('a disabled icon button is faint and keeps its size',
      (WidgetTester tester) async {
    Widget button(VoidCallback? onPressed,
            {TpDensity density = TpDensity.standard, BoxConstraints? bounds}) =>
        TpIconButton(
          density: density,
          constraints: bounds,
          onPressed: onPressed,
          icon: const ColoredBox(
              color: Color(0xFFFFFFFF), child: SizedBox.square(dimension: 20)),
        );
    Future<Color> icon() async => (await Pixels.of(tester))
        .at(tester.getCenter(find.byType(TpIconButton)));
    Size size() => tester.getSize(find.byType(TpIconButton));

    await show(tester, button(() {}));
    expect(await icon(), looksLike(const Color(0xFFFFFFFF)));
    expect(size(), const Size(40, 40));
    await show(tester, button(null));
    expect(await icon(),
        looksLike(Color.lerp(_colors.bgApp, const Color(0xFFFFFFFF), 0.4)!));
    expect(size(), const Size(40, 40));

    await show(tester, button(() {}, density: TpDensity.compact));
    expect(size(), const Size(36, 32),
        reason:
            'a compact button gives up height, and what is around its icon');
    await show(
        tester,
        button(() {},
            bounds: const BoxConstraints(minWidth: 60, maxWidth: 50)));
    expect(size().width, 60, reason: 'the minimum wins');
  }, variant: TargetPlatformVariant.only(TargetPlatform.linux));

  testWidgets('a tooltip leaves with the focus that brought it',
      (WidgetTester tester) async {
    await show(
      tester,
      Row(
        mainAxisSize: MainAxisSize.min,
        children: <Widget>[
          TpIconButton(
              tooltip: 'Copy Peer ID',
              onPressed: () {},
              icon: const TpIcon(TpIcons.copy)),
          TpButton(label: 'Close', onPressed: () {}),
        ],
      ),
    );
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.pumpAndSettle();
    expect(find.text('Copy Peer ID'), findsOneWidget);

    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.pumpAndSettle();
    expect(find.text('Copy Peer ID'), findsNothing);
  });

  testWidgets('a toast that is pressed as its time runs out leaves once',
      (WidgetTester tester) async {
    late BuildContext page;
    tester.view.physicalSize = const Size(600, 400);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(tpTestApp(
      toastHost: true,
      home: Builder(builder: (BuildContext context) {
        page = context;
        return const SizedBox.expand();
      }),
    ));
    TpToast.show(page, 'Copied', duration: const Duration(seconds: 1));
    TpToast.show(page, 'Profile deleted', duration: const Duration(seconds: 3));
    await tester.pumpAndSettle();

    // Both the press and the timer ask it to leave.
    await tester.pump(const Duration(milliseconds: 790));
    await tester.tap(find.text('Copied'));
    await tester.pump(const Duration(milliseconds: 20));
    await tester.pumpAndSettle();
    expect(find.text('Copied'), findsNothing);
    expect(find.text('Profile deleted'), findsOneWidget,
        reason: 'the next one is not skipped');

    await tester.pump(const Duration(seconds: 2));
    expect(find.text('Profile deleted'), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 3));
    expect(tester.takeException(), isNull);
  });

  testWidgets('a dialog leaves room only between the parts it has',
      (WidgetTester tester) async {
    Future<double> height(
        {bool title = false,
        bool content = false,
        bool actions = false}) async {
      await show(
        tester,
        TpDialog(
          title: title ? const SizedBox(height: 10) : null,
          content: content ? const SizedBox(height: 10) : null,
          actions: <Widget>[if (actions) const SizedBox(height: 10)],
        ),
      );
      return tester.getSize(find.byType(TpSurface)).height;
    }

    final double alone = await height(title: true);
    expect(await height(content: true), alone);
    final double both = await height(title: true, content: true);
    expect(both, greaterThan(alone + 10));
    expect(await height(title: true, content: true, actions: true),
        greaterThan(both + 10));
  });

  group('a button', () {
    Size size(WidgetTester tester) => tester.getSize(find.byType(TpButton));

    testWidgets('keeps its height, and gives the label room',
        (WidgetTester tester) async {
      await show(tester, TpButton(label: 'OK', onPressed: () {}));
      final Rect ok = tester.getRect(find.byType(TpButton));
      final Rect label = tester.getRect(find.text('OK'));
      expect(ok.height, 32);
      expect(label.left - ok.left, 24);
      expect(ok.right - label.right, 24);

      await show(
          tester,
          TpButton(
              label: '', variant: TpButtonVariant.ghost, onPressed: () {}));
      expect(size(tester).width, 56, reason: 'the narrowest button');
      await show(tester,
          TpButton(label: 'OK', density: TpDensity.standard, onPressed: () {}));
      expect(size(tester).height, 40);
    }, variant: TargetPlatformVariant.only(TargetPlatform.linux));

    testWidgets('is high enough for a finger on a phone',
        (WidgetTester tester) async {
      await show(tester, TpButton(label: 'OK', onPressed: () {}));
      expect(size(tester).height, 48);
      expect(size(tester).width, greaterThanOrEqualTo(48));
    }, variant: TargetPlatformVariant.only(TargetPlatform.android));

    testWidgets('has a fixed size only when it is given both sides',
        (WidgetTester tester) async {
      Future<Size> sized(double? width, double? height) async {
        await show(
            tester,
            TpButton(
                label: 'OK', width: width, height: height, onPressed: () {}));
        return size(tester);
      }

      final Size natural = await sized(null, null);
      expect(await sized(200, 50), const Size(248, 50));
      expect(await sized(200, null), natural);
      expect(await sized(null, 50), natural);
    }, variant: TargetPlatformVariant.only(TargetPlatform.linux));

    testWidgets('puts its icon before the label', (WidgetTester tester) async {
      for (final TpButtonVariant variant in TpButtonVariant.values) {
        await show(
            tester,
            TpButton(
                label: 'Paste',
                variant: variant,
                icon: const TpIcon(TpIcons.copy, size: 18),
                onPressed: () {}));
        final Rect box = tester.getRect(find.byType(TpButton));
        final Rect icon = tester.getRect(find.byType(TpIcon));
        final Rect label = tester.getRect(find.text('Paste'));
        final bool ghost = variant == TpButtonVariant.ghost ||
            variant == TpButtonVariant.dangerGhost;
        expect(label.left - icon.right, 8);
        expect(icon.left - box.left, ghost ? 12 : 16);
        expect(box.right - label.right, ghost ? 16 : 24);
      }
    }, variant: TargetPlatformVariant.only(TargetPlatform.linux));

    testWidgets('looks like what it does', (WidgetTester tester) async {
      Future<Color> fill(TpButtonVariant variant,
          {bool enabled = true, Color? disabledColor}) async {
        await show(
            tester,
            TpButton(
                label: 'OK',
                variant: variant,
                disabledColor: disabledColor,
                onPressed: enabled ? () {} : null));
        return (await Pixels.of(tester)).at(
            tester.getRect(find.byType(TpButton)).centerLeft +
                const Offset(6, 0));
      }

      expect(await fill(TpButtonVariant.primary), looksLike(_colors.accent));
      expect(await fill(TpButtonVariant.danger), looksLike(_colors.danger));
      expect(await fill(TpButtonVariant.ghost), looksLike(_colors.bgApp));
      expect(await fill(TpButtonVariant.primary, enabled: false),
          looksLike(_colors.bgRaised, tolerance: 2));
      expect(await fill(TpButtonVariant.ghost, enabled: false),
          looksLike(_colors.bgApp, tolerance: 2));
      const Color marked = Color(0xFF335577);
      expect(
          await fill(TpButtonVariant.primary,
              enabled: false, disabledColor: marked),
          looksLike(marked));

      await show(
          tester,
          TpButton(
              label: 'OK', variant: TpButtonVariant.ghost, onPressed: () {}));
      final Offset center = tester.getCenter(find.byType(TpButton));
      await mouseAt(tester, center);
      expect(
          (await Pixels.of(tester)).at(
              tester.getRect(find.byType(TpButton)).centerLeft +
                  const Offset(6, 0)),
          looksLike(Color.alphaBlend(_colors.accentSoft, _colors.bgApp)));
    });
  });
}
