import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/home/home_tab_view.dart';

import '../../support/fake_contact.dart';
import '../../support/control_finders.dart';
import 'support/layout_harness.dart';

/// The narrow layout's Call/Chat tabs.
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(Harness.loadAppFont);

  Future<void> pumpNarrow(WidgetTester tester) async {
    final harness = await Harness.create();
    harness.addContact(FakeContact(id: 'c1', contactNickname: 'Grace Hopper'));
    setCanvasSize(tester, const Size(605, 892));
    await pumpApp(tester, harness);
  }

  Color? background(WidgetTester tester) {
    final Container view = tester.widget<Container>(find
        .ancestor(of: find.byType(TpTabs), matching: find.byType(Container))
        .first);
    return (view.decoration! as BoxDecoration).color;
  }

  testWidgets('Call and Chat tabs switch pages by tap and arrow keys',
      (WidgetTester tester) async {
    await pumpNarrow(tester);
    final TpColors colors = TpThemeData.dark().colors;

    expect(tester.getSemantics(find.bySemanticsLabel('Call')),
        isSemantics(label: 'Call', isSelected: true));
    expect(tester.getSemantics(find.bySemanticsLabel('Chat')),
        isSemantics(label: 'Chat', isSelected: false));
    expect(find.text('Output Volume'), findsOneWidget);
    expect(find.text('Chat disabled'), findsNothing);
    expect(background(tester), colors.bgRaised);

    await tester.tap(find.bySemanticsLabel('Chat'));
    await tester.pumpAndSettle();
    expect(tester.getSemantics(find.bySemanticsLabel('Chat')),
        isSemantics(label: 'Chat', isSelected: true));
    expect(find.text('Chat disabled'), findsOneWidget);
    expect(find.text('Output Volume'), findsNothing);
    expect(background(tester), colors.bgPanel);

    // With the Chat tab focused, Left moves back to the call controls.
    Focus.of(tester.element(svgIcon('Chat'))).requestFocus();
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
    await tester.pumpAndSettle();
    expect(tester.getSemantics(find.bySemanticsLabel('Call')),
        isSemantics(label: 'Call', isSelected: true));
    expect(find.text('Output Volume'), findsOneWidget);
    expect(background(tester), colors.bgRaised);
  });

  testWidgets('the tab header keeps its 50 px height',
      (WidgetTester tester) async {
    await pumpNarrow(tester);

    final Rect view = tester.getRect(find.byType(HomeTabView));
    final Rect pages = tester.getRect(find.byType(PageView));
    expect(pages.top - view.top, 50,
        reason: 'the pages start where they did under the Material tab bar');
    expect(pages.bottom, view.bottom);
  });
}
