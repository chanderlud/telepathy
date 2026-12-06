@Tags(<String>['golden'])
library;

import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../support.dart';

class _Label extends StatelessWidget {
  const _Label(this.text);
  final String text;

  @override
  Widget build(BuildContext context) => SizedBox(
        width: 120,
        child: Text(text,
            style: context.tp.type.small
                .copyWith(color: context.tp.colors.textMuted)),
      );
}

Widget _row(String label, List<Widget> children) => Padding(
      padding: const EdgeInsets.only(bottom: 14),
      child: Row(children: <Widget>[
        _Label(label),
        for (final Widget c in children) ...<Widget>[
          c,
          const SizedBox(width: 16)
        ],
      ]),
    );

Widget _gallery() {
  return Builder(builder: (BuildContext context) {
    final TpThemeData theme = context.tp;
    return Padding(
      padding: const EdgeInsets.all(24),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          _row('Buttons', <Widget>[
            TpButton(label: 'Save', onPressed: () {}),
            TpButton(
                label: 'Later',
                variant: TpButtonVariant.ghost,
                onPressed: () {}),
            TpButton(
                label: 'Delete',
                variant: TpButtonVariant.danger,
                onPressed: () {}),
            const TpButton(label: 'Disabled', onPressed: null),
            TpButton(label: 'Call', width: 100, height: 40, onPressed: () {}),
          ]),
          _row('Icon buttons', <Widget>[
            TpIconButton(
                icon: const TpIcon(TpIcons.microphone, size: 28),
                semanticLabel: 'Mute',
                onPressed: () {}),
            TpIconButton(
                icon: const TpIcon(TpIcons.phoneOff, size: 28),
                semanticLabel: 'End call',
                onPressed: () {}),
            const TpIconButton(
                icon: TpIcon(TpIcons.settings, size: 28),
                semanticLabel: 'Settings',
                onPressed: null),
            TpIconButton(
                key: const ValueKey<String>('hover-target'),
                icon: const TpIcon(TpIcons.copy, size: 24),
                tooltip: 'Copy Peer ID',
                onPressed: () {}),
          ]),
          _row('Switches', <Widget>[
            TpSwitch(value: true, onChanged: (_) {}),
            TpSwitch(value: false, onChanged: (_) {}),
            const TpSwitch(value: true, onChanged: null),
            const TpSwitch(value: false, onChanged: null),
          ]),
          _row('Sliders', <Widget>[
            SizedBox(width: 160, child: TpSlider(value: 0, onChanged: (_) {})),
            SizedBox(
                width: 160, child: TpSlider(value: 0.4, onChanged: (_) {})),
            SizedBox(width: 160, child: TpSlider(value: 1, onChanged: (_) {})),
            const SizedBox(
                width: 160, child: TpSlider(value: 0.6, onChanged: null)),
          ]),
          _row('Misc', <Widget>[
            const TpAvatar(radius: 17, child: TpIcon(TpIcons.profile)),
            const TpAvatar(radius: 22, child: TpIcon(TpIcons.group, size: 26)),
            TpChip(
              outlined: true,
              child: Row(mainAxisSize: MainAxisSize.min, children: <Widget>[
                Container(
                    width: 8,
                    height: 8,
                    decoration: BoxDecoration(
                        color: theme.colors.success, shape: BoxShape.circle)),
                const SizedBox(width: 6),
                const Text('Ada Lovelace'),
              ]),
            ),
            const TpChip(child: Text('Grace Hopper')),
            const SizedBox(width: 120, child: TpDivider()),
          ]),
          _row('Icons', <Widget>[
            for (final String icon in const <String>[
              TpIcons.chat,
              TpIcons.close,
              TpIcons.checkCircle,
              TpIcons.errorCircle,
              TpIcons.warning,
              TpIcons.phone,
              TpIcons.trash,
              TpIcons.plus,
            ])
              TpIcon(icon),
            TpIcon(TpIcons.warning, color: theme.colors.warning),
            TpIcon(TpIcons.errorCircle, color: theme.colors.dangerText),
            TpIcon(TpIcons.checkCircle, color: theme.colors.success),
          ]),
          SizedBox(
            width: 400,
            height: 120,
            child: DecoratedBox(
              decoration: BoxDecoration(
                color: theme.colors.bgPanel,
                borderRadius: BorderRadius.circular(theme.radii.lg),
              ),
              child: const TpTabs(
                tabs: <TpTab>[
                  TpTab(icon: TpIcons.phone, label: 'Call'),
                  TpTab(icon: TpIcons.chat, label: 'Chat'),
                ],
                children: <Widget>[
                  Center(child: Text('Call controls')),
                  Center(child: Text('Chat')),
                ],
              ),
            ),
          ),
        ],
      ),
    );
  });
}

Future<void> _pump(WidgetTester tester) async {
  await tester.binding.setSurfaceSize(const Size(980, 560));
  addTearDown(() => tester.binding.setSurfaceSize(null));
  await tester.pumpWidget(tpTestApp(home: _gallery()));
  await tester.pumpAndSettle();
}

void main() {
  setUpAll(loadNunito);

  testWidgets('gallery', (WidgetTester tester) async {
    await _pump(tester);
    await expectLater(
        find.byType(WidgetsApp), matchesGoldenFile('goldens/core_gallery.png'));
  });

  testWidgets('hover, tooltip, and keyboard focus',
      (WidgetTester tester) async {
    await _pump(tester);
    final TestGesture mouse =
        await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(location: Offset.zero);
    addTearDown(mouse.removePointer);
    await mouse.moveTo(tester.getCenter(find.text('Save')));
    await tester.pump(const Duration(milliseconds: 200));
    await mouse.moveTo(
        tester.getCenter(find.byKey(const ValueKey<String>('hover-target'))));
    await tester.pump(const Duration(milliseconds: 700));
    await tester.pump(const Duration(milliseconds: 200));
    // Keyboard focus on the first button.
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.pump(const Duration(milliseconds: 200));
    await expectLater(
        find.byType(WidgetsApp), matchesGoldenFile('goldens/core_states.png'));
  });

  testWidgets('slider drag bubble', (WidgetTester tester) async {
    await tester.binding.setSurfaceSize(const Size(420, 140));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    double value = 0.3;
    await tester.pumpWidget(tpTestApp(
      home: Center(
        child: SizedBox(
          width: 300,
          child: StatefulBuilder(
            builder: (BuildContext context, StateSetter setState) => TpSlider(
              value: value,
              min: 0,
              max: 1,
              label: '${(value * 100).round()}%',
              onChanged: (double v) => setState(() => value = v),
            ),
          ),
        ),
      ),
    ));
    final Rect rect = tester.getRect(find.byType(TpSlider));
    final TestGesture drag = await tester
        .startGesture(rect.centerLeft + Offset(rect.width * 0.3, 0));
    await drag.moveBy(const Offset(40, 0));
    await drag.moveBy(const Offset(40, 0));
    await tester.pump();
    await expectLater(
        find.byType(WidgetsApp), matchesGoldenFile('goldens/slider_drag.png'));
    await drag.up();
  });
}
