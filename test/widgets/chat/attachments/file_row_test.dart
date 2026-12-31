import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/widgets/chat/attachments/file_row.dart';

import '../../../support/test_page.dart';
import '../../home/support/layout_harness.dart' show Harness;

void main() {
  setUpAll(Harness.loadAppFont);

  Future<String> shown(WidgetTester tester, String name,
      {double width = 200, double textScale = 1}) async {
    await pumpPageInShell(
      tester,
      MediaQuery(
        data: MediaQueryData(textScaler: TextScaler.linear(textScale)),
        child: Align(
          alignment: Alignment.topLeft,
          child: SizedBox(width: width, child: FileName(name)),
        ),
      ),
    );
    expect(tester.takeException(), isNull);
    return tester.widget<Text>(find.byType(Text)).data!;
  }

  testWidgets('a long name keeps its start, its end and its extension',
      (WidgetTester tester) async {
    expect(await shown(tester, 'minutes.pdf'), 'minutes.pdf');

    const String long = 'Q3 budget, harbour redevelopment, version 12.pdf.exe';
    final String text = await shown(tester, long);
    expect(text, startsWith('Q3 budget'));
    expect(text, contains('…'));
    expect(text, endsWith('12.pdf.exe'));
    expect(find.bySemanticsLabel(long), findsOneWidget);
  });

  testWidgets('a name whose extension does not fit wraps instead',
      (WidgetTester tester) async {
    const String name = 'setup.appinstaller';
    expect(await shown(tester, name, width: 120, textScale: 2), name);
    expect(tester.getSize(find.byType(Text)).height, greaterThan(50));
  });

  testWidgets('an unknown, very long extension is shown in full',
      (WidgetTester tester) async {
    const String name = 'report.pdf-really-this-is-a-program';
    expect(await shown(tester, name, width: 120), name);
  });
}
