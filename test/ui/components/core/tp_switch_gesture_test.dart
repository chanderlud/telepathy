import 'dart:ui' show PointerDeviceKind;

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../support.dart';

/// A switch whose value and enabled state the test drives from outside.
class _Rig extends StatefulWidget {
  const _Rig({this.scrollable = false});

  /// Puts the switch in a long scrolling list.
  final bool scrollable;

  @override
  State<_Rig> createState() => _RigState();
}

class _RigState extends State<_Rig> {
  final ValueNotifier<bool> enabled = ValueNotifier<bool>(true);
  final List<bool> changes = <bool>[];
  bool value = false;

  @override
  void dispose() {
    enabled.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return ValueListenableBuilder<bool>(
      valueListenable: enabled,
      builder: (BuildContext context, bool on, Widget? _) {
        final Widget sw = TpSwitch(
          value: value,
          semanticLabel: 'Automatic update checks',
          onChanged: !on
              ? null
              : (bool next) {
                  setState(() => value = next);
                  changes.add(next);
                },
        );
        return tpTestApp(
          home: widget.scrollable
              ? ListView(children: <Widget>[
                  const SizedBox(height: 300),
                  Center(child: sw),
                  const SizedBox(height: 900),
                ])
              : Center(child: sw),
        );
      },
    );
  }
}

/// Where the knob sits: -1 is off, 1 is on.
Alignment _knob(WidgetTester tester) => tester
    .widget<AnimatedAlign>(find.descendant(
        of: find.byType(TpSwitch), matching: find.byType(AnimatedAlign)))
    .alignment as Alignment;

_RigState _rig(WidgetTester tester) => tester.state(find.byType(_Rig));

Future<TestGesture> _press(WidgetTester tester) async {
  final TestGesture mouse =
      await tester.createGesture(kind: PointerDeviceKind.mouse);
  await mouse.addPointer(location: Offset.zero);
  await tester.pump();
  await mouse.down(tester.getCenter(find.byType(TpSwitch)));
  await tester.pump();
  return mouse;
}

/// A mouse press that drifts, a returning drag, a trackpad pan, and a
/// switch that is disabled mid-drag.
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  for (final double drift in <double>[2, -3, 6]) {
    testWidgets('a mouse press that drifts $drift px toggles like a click',
        (WidgetTester tester) async {
      await tester.pumpWidget(const _Rig());
      final TestGesture mouse = await _press(tester);

      await mouse.moveBy(Offset(drift, 0));
      await tester.pump();
      await mouse.up();
      await tester.pumpAndSettle();

      expect(_rig(tester).changes, <bool>[true]);
      expect(_knob(tester), const Alignment(1, 0));
    });
  }

  testWidgets('a drag that comes back to where it started changes nothing',
      (WidgetTester tester) async {
    await tester.pumpWidget(const _Rig());
    final TestGesture mouse = await _press(tester);

    await mouse.moveBy(const Offset(12, 0));
    await tester.pump();
    expect(_knob(tester).x, greaterThan(-1), reason: 'the knob follows');
    await mouse.moveBy(const Offset(-12, 0));
    await tester.pump();
    await mouse.up();
    await tester.pumpAndSettle();

    expect(_rig(tester).changes, isEmpty);
    expect(_knob(tester), const Alignment(-1, 0));
  });

  testWidgets(
      'a trackpad pan over the switch scrolls the list without toggling it',
      (WidgetTester tester) async {
    await tester.pumpWidget(const _Rig(scrollable: true));
    final TestGesture pan =
        await tester.createGesture(kind: PointerDeviceKind.trackpad);

    await pan.panZoomStart(tester.getCenter(find.byType(TpSwitch)));
    await tester.pump();
    await pan.panZoomUpdate(tester.getCenter(find.byType(TpSwitch)),
        pan: const Offset(40, -24));
    await tester.pump();
    await pan.panZoomEnd();
    await tester.pumpAndSettle();

    expect(_rig(tester).changes, isEmpty, reason: 'scrolling is not a toggle');
    expect(
        tester.state<ScrollableState>(find.byType(Scrollable)).position.pixels,
        greaterThan(0),
        reason: 'the list scrolls');
  });

  testWidgets('a switch disabled mid-drag rests its knob when re-enabled',
      (WidgetTester tester) async {
    await tester.pumpWidget(const _Rig());
    final TestGesture mouse = await _press(tester);
    await mouse.moveBy(const Offset(6, 0));
    await tester.pump();
    expect(_knob(tester).x, greaterThan(-1));

    _rig(tester).enabled.value = false;
    await tester.pump();
    await mouse.up();
    await tester.pump();
    _rig(tester).enabled.value = true;
    await tester.pumpAndSettle();

    expect(_knob(tester), const Alignment(-1, 0),
        reason: 'the knob returns to the value it shows');
    expect(_rig(tester).changes, isEmpty);
  });

  // A press that leaves the switch is a cancelled click: neither a drag of
  // the thumb nor a click.
  const List<(PointerDeviceKind, double)> slides =
      <(PointerDeviceKind, double)>[
    (PointerDeviceKind.mouse, 120.0),
    (PointerDeviceKind.touch, 60.0),
  ];
  for (final (PointerDeviceKind kind, double away) in slides) {
    final String label =
        'a ${kind.name} press that slides off the switch changes nothing';
    testWidgets(label, (WidgetTester tester) async {
      await tester.pumpWidget(const _Rig());
      final TestGesture pointer = await tester.createGesture(kind: kind);
      if (kind == PointerDeviceKind.mouse) {
        await pointer.addPointer(location: Offset.zero);
        await tester.pump();
      }
      await pointer.down(tester.getCenter(find.byType(TpSwitch)));
      await tester.pump();

      await pointer.moveBy(Offset(0, away));
      await tester.pump();
      await pointer.up();
      await tester.pumpAndSettle();

      expect(_rig(tester).changes, isEmpty,
          reason: 'leaving the switch cancels the press');
      expect(_knob(tester), const Alignment(-1, 0));
    });
  }
}
