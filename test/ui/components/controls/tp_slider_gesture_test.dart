import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/components/controls/tp_slider.dart';

import '../../support.dart';

class _SliderGestureHarness extends StatefulWidget {
  const _SliderGestureHarness({this.scrollable = false});

  final bool scrollable;

  @override
  State<_SliderGestureHarness> createState() => _SliderGestureHarnessState();
}

class _SliderGestureHarnessState extends State<_SliderGestureHarness> {
  double _value = 0.2;
  final List<String> _events = <String>[];

  @override
  Widget build(BuildContext context) {
    final Widget slider = Align(
      alignment: Alignment.centerLeft,
      child: SizedBox(
        width: 300,
        child: TpSlider(
          value: _value,
          label: '${(_value * 100).round()}%',
          semanticLabel: 'Speaker volume',
          onChangeStart: (double value) =>
              _events.add('start ${value.toStringAsFixed(2)}'),
          onChanged: (double value) {
            setState(() => _value = value);
            _events.add('changed ${value.toStringAsFixed(2)}');
          },
          onChangeEnd: (double value) =>
              _events.add('end ${value.toStringAsFixed(2)}'),
        ),
      ),
    );
    if (widget.scrollable) {
      return ListView(
        children: <Widget>[slider, const SizedBox(height: 1200)],
      );
    }
    return Center(child: slider);
  }
}

_SliderGestureHarnessState _state(WidgetTester tester) =>
    tester.state<_SliderGestureHarnessState>(
      find.byType(_SliderGestureHarness),
    );

void main() {
  testWidgets('click commits on release with one complete callback lifecycle',
      (WidgetTester tester) async {
    await tester.pumpWidget(tpTestApp(home: const _SliderGestureHarness()));
    final Rect track = tester.getRect(find.byType(TpSlider));
    final TestGesture click = await tester.startGesture(
      track.centerLeft + Offset(track.width * 0.75, 0),
    );
    await tester.pump(const Duration(milliseconds: 150));

    expect(_state(tester)._value, 0.2);
    expect(_state(tester)._events, isEmpty);

    await click.up();
    await tester.pump();
    expect(_state(tester)._value, closeTo(0.75, 0.001));
    expect(_state(tester)._events, <String>[
      'start 0.20',
      'changed 0.75',
      'end 0.75',
    ]);
  });

  testWidgets('press then vertical scroll does not change the slider',
      (WidgetTester tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.android;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    await tester.pumpWidget(
      tpTestApp(home: const _SliderGestureHarness(scrollable: true)),
    );
    final Rect track = tester.getRect(find.byType(TpSlider));
    final TestGesture gesture = await tester.startGesture(track.center);
    await tester.pump(const Duration(milliseconds: 150));
    await gesture.moveBy(const Offset(0, -20));
    await tester.pump();
    await gesture.moveBy(const Offset(0, -100));
    await tester.pump();
    await gesture.up();
    await tester.pump();

    final ScrollableState list = tester.state<ScrollableState>(
      find.byType(Scrollable),
    );
    expect(list.position.pixels, greaterThan(0));
    expect(
      _state(tester)._value,
      0.2,
      reason: 'callbacks were ${_state(tester)._events}',
    );
    expect(_state(tester)._events, isEmpty);
  });

  testWidgets('horizontal drag updates continuously with one start and end',
      (WidgetTester tester) async {
    await tester.pumpWidget(tpTestApp(home: const _SliderGestureHarness()));
    final Rect track = tester.getRect(find.byType(TpSlider));
    final Offset start = track.centerLeft + Offset(track.width * 0.2, 0);
    final TestGesture drag = await tester.startGesture(start);
    await drag.moveBy(const Offset(40, 0));
    await tester.pump();
    final double intermediate = _state(tester)._value;
    await drag.moveBy(const Offset(50, 0));
    await tester.pump();

    expect(intermediate, greaterThan(0.2));
    expect(_state(tester)._value, closeTo(0.5, 0.001));
    expect(find.text('50%'), findsOneWidget);

    await drag.up();
    await tester.pump();
    expect(find.text('50%'), findsNothing);
    expect(
      _state(tester)
          ._events
          .where((String event) => event.startsWith('start'))
          .toList(),
      <String>['start 0.20'],
    );
    expect(
      _state(tester)
          ._events
          .where((String event) => event.startsWith('end'))
          .toList(),
      <String>['end 0.50'],
    );
    expect(
      _state(tester)._events.where(
            (String event) => event.startsWith('changed'),
          ),
      isNotEmpty,
    );
  });

  testWidgets('canceling a horizontal drag ends the interaction',
      (WidgetTester tester) async {
    await tester.pumpWidget(tpTestApp(home: const _SliderGestureHarness()));
    final Rect track = tester.getRect(find.byType(TpSlider));
    final TestGesture drag = await tester.startGesture(
      track.centerLeft + Offset(track.width * 0.2, 0),
    );
    await drag.moveBy(const Offset(90, 0));
    await tester.pump();
    final double draggedValue = _state(tester)._value;
    expect(draggedValue, greaterThan(0.2));

    await drag.cancel();
    await tester.pump();
    expect(_state(tester)._value, draggedValue);
    expect(
      _state(tester)
          ._events
          .where((String event) => event.startsWith('start'))
          .toList(),
      <String>['start 0.20'],
    );
    expect(
      _state(tester)
          ._events
          .where((String event) => event.startsWith('end'))
          .toList(),
      <String>['end ${draggedValue.toStringAsFixed(2)}'],
    );
    expect(
      find.text('${(draggedValue * 100).round()}%'),
      findsNothing,
      reason: 'the value bubble hides after cancellation',
    );
  });
}
