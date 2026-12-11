import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../support.dart';

void main() {
  testWidgets('outlined fields and selects lay out inside an auto-width dialog',
      (WidgetTester tester) async {
    await tester.binding.setSurfaceSize(const Size(900, 700));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    await tester.pumpWidget(tpTestApp(
      home: Builder(
        builder: (BuildContext context) => Center(
          child: TpPressable(
            onPressed: () => showTpDialog<void>(
              context: context,
              builder: (_) => TpDialog(
                title: const Text('Edit Grace Hopper'),
                content: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: <Widget>[
                    TpTextField(
                      label: 'Nickname',
                      controller: TextEditingController(text: 'Grace'),
                    ),
                    const SizedBox(height: 12),
                    TpSelect<String>(
                      label: 'Output device',
                      items: const <TpSelectItem<String>>[
                        TpSelectItem<String>(
                            value: 'default', label: 'System default'),
                        TpSelectItem<String>(
                            value: 'usb', label: 'USB headset – Zoë'),
                      ],
                      value: 'default',
                      onSelected: (_) {},
                    ),
                  ],
                ),
              ),
            ),
            child: const Text('Edit'),
          ),
        ),
      ),
    ));
    await tester.tap(find.text('Edit'));
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull);
    expect(find.text('Edit Grace Hopper'), findsOneWidget);
    final double width = tester.getSize(find.byType(TpTextField)).width;
    expect(width, greaterThan(200));
    expect(tester.getSize(find.byType(TpSelect<String>)).width, width);
  });
}
