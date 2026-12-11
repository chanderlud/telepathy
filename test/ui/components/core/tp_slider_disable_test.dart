import 'dart:ui' show PointerDeviceKind;

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../support.dart';

/// A slider whose callback the test can take away mid-drag, the way the
/// screenshare settings do when capture stops.
class _Rig extends StatefulWidget {
  const _Rig();

  @override
  State<_Rig> createState() => _RigState();
}

class _RigState extends State<_Rig> {
  final ValueNotifier<bool> enabled = ValueNotifier<bool>(true);
  final List<double> ends = <double>[];
  double value = 40;

  @override
  void dispose() {
    enabled.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return ValueListenableBuilder<bool>(
      valueListenable: enabled,
      builder: (BuildContext context, bool on, Widget? _) => tpTestApp(
        home: Center(
          child: SizedBox(
            width: 240,
            child: TpSlider(
              value: value,
              min: 0,
              max: 100,
              label: '40',
              onChanged: !on
                  ? null
                  : (double next) {
                      setState(() => value = next);
                    },
              onChangeEnd: ends.add,
            ),
          ),
        ),
      ),
    );
  }
}

_RigState _rig(WidgetTester tester) => tester.state(find.byType(_Rig));

/// The value bubble is the only place that shows the label.
Future<TestGesture> _startDrag(WidgetTester tester) async {
  final TestGesture mouse =
      await tester.createGesture(kind: PointerDeviceKind.mouse);
  await mouse.addPointer(location: Offset.zero);
  await tester.pump();
  await mouse.down(tester.getCenter(find.byType(TpSlider)));
  await mouse.moveBy(const Offset(30, 0));
  await tester.pump();
  expect(find.text('40'), findsOneWidget, reason: 'the bubble is up');
  return mouse;
}

/// A slider disabled in the middle of a drag must end the interaction.
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  testWidgets(
      'a slider disabled mid-drag ends the interaction and drops its bubble',
      (WidgetTester tester) async {
    await tester.pumpWidget(const _Rig());
    final TestGesture mouse = await _startDrag(tester);
    final double valueWhenDisabled = _rig(tester).value;

    _rig(tester).enabled.value = false;
    await tester.pump();

    expect(find.text('40'), findsNothing,
        reason: 'the value bubble leaves with the interaction');
    expect(_rig(tester).ends, <double>[valueWhenDisabled],
        reason: 'the interaction that started gets its end');

    // Releasing later changes nothing more.
    await mouse.up();
    await tester.pump();
    expect(_rig(tester).ends, hasLength(1));
  });

  testWidgets('a slider that stays enabled keeps its bubble until release',
      (WidgetTester tester) async {
    await tester.pumpWidget(const _Rig());
    await _startDrag(tester);

    await tester.pump(const Duration(seconds: 1));

    expect(find.text('40'), findsOneWidget);
    expect(_rig(tester).ends, isEmpty);
  });

  testWidgets(
      'a page that rebuilds from the end callback is not rebuilt during '
      'build', (WidgetTester tester) async {
    await tester.pumpWidget(const _RebuildingPage());
    await tester.pumpAndSettle();
    final _RebuildingPageState page =
        tester.state<_RebuildingPageState>(find.byType(_RebuildingPage));
    final TestGesture mouse =
        await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(location: Offset.zero);
    await tester.pump();
    await mouse.down(tester.getCenter(find.byType(TpSlider)));
    await mouse.moveBy(const Offset(30, 0));
    await tester.pump();

    page.enabled.value = false;
    await tester.pump();

    expect(tester.takeException(), isNull,
        reason: 'the end callback runs after the frame, not during it');
    expect(page.ends, 1);
    await mouse.up();
  });
}

/// A page whose end callback rebuilds the page, with the enabled flag
/// supplied by a narrower builder, as the settings pages do.
class _RebuildingPage extends StatefulWidget {
  const _RebuildingPage();

  @override
  State<_RebuildingPage> createState() => _RebuildingPageState();
}

class _RebuildingPageState extends State<_RebuildingPage> {
  final ValueNotifier<bool> enabled = ValueNotifier<bool>(true);
  int ends = 0;

  @override
  void dispose() {
    enabled.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return tpTestApp(
      home: Center(
        child: SizedBox(
          width: 240,
          child: ValueListenableBuilder<bool>(
            valueListenable: enabled,
            builder: (BuildContext context, bool on, Widget? _) => TpSlider(
              value: 40,
              min: 0,
              max: 100,
              label: '40',
              onChanged: !on ? null : (double _) {},
              onChangeEnd: (double _) => setState(() => ends++),
            ),
          ),
        ),
      ),
    );
  }
}
