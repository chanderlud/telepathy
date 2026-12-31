import 'dart:ui' show PointerDeviceKind;

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/components/controls/tp_switch.dart';

import '../../support.dart';

class _SwitchHarness extends StatefulWidget {
  const _SwitchHarness();

  @override
  State<_SwitchHarness> createState() => _SwitchHarnessState();
}

class _SwitchHarnessState extends State<_SwitchHarness> {
  final FocusNode _focusNode = FocusNode();
  bool _value = false;
  final List<bool> _changes = <bool>[];

  @override
  void dispose() {
    _focusNode.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return Center(
      child: TpSwitch(
        value: _value,
        focusNode: _focusNode,
        semanticLabel: 'Automatic update checks',
        onChanged: (bool value) {
          setState(() => _value = value);
          _changes.add(value);
        },
      ),
    );
  }
}

_SwitchHarnessState _state(WidgetTester tester) =>
    tester.state<_SwitchHarnessState>(find.byType(_SwitchHarness));

Finder _knob() => find.descendant(
      of: find.byType(AnimatedAlign),
      matching: find.byType(Container),
    );

double _knobOffset(WidgetTester tester) =>
    tester.getCenter(_knob()).dx - tester.getCenter(find.byType(TpSwitch)).dx;

void main() {
  testWidgets('drag past the midpoint follows the thumb and toggles once',
      (WidgetTester tester) async {
    await tester.pumpWidget(tpTestApp(home: const _SwitchHarness()));
    await tester.pumpAndSettle();
    final double initialOffset = _knobOffset(tester);
    final TestGesture drag = await tester.startGesture(
      tester.getCenter(_knob()),
    );
    await drag.moveBy(const Offset(24, 0));
    await tester.pump();

    expect(_knobOffset(tester), greaterThan(initialOffset));
    expect(_state(tester)._changes, isEmpty);

    await drag.up();
    await tester.pumpAndSettle();

    expect(_state(tester)._value, isTrue);
    expect(_state(tester)._changes, <bool>[true]);
    expect(_knobOffset(tester), greaterThan(0));
  });

  testWidgets(
      'a drag that returns to where it started snaps back without toggling',
      (WidgetTester tester) async {
    await tester.pumpWidget(tpTestApp(home: const _SwitchHarness()));
    await tester.pumpAndSettle();
    final double initialOffset = _knobOffset(tester);
    final TestGesture drag = await tester.startGesture(
      tester.getCenter(_knob()),
      kind: PointerDeviceKind.mouse,
    );
    await drag.moveBy(const Offset(12, 0));
    await tester.pump();
    expect(_knobOffset(tester), greaterThan(initialOffset));

    await drag.moveBy(const Offset(-12, 0));
    await tester.pump();
    await drag.up();
    await tester.pumpAndSettle();
    expect(_state(tester)._value, isFalse);
    expect(_state(tester)._changes, isEmpty);
    expect(_knobOffset(tester), closeTo(initialOffset, 0.001));
  });

  testWidgets('tap, Space, and Enter keep their activation behavior',
      (WidgetTester tester) async {
    await tester.pumpWidget(tpTestApp(home: const _SwitchHarness()));
    await tester.tap(find.byType(TpSwitch));
    await tester.pumpAndSettle();
    expect(_state(tester)._changes, <bool>[true]);

    _state(tester)._focusNode.requestFocus();
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.space);
    await tester.pumpAndSettle();
    expect(_state(tester)._changes, <bool>[true, false]);

    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(_state(tester)._changes, <bool>[true, false, true]);
  });
}
