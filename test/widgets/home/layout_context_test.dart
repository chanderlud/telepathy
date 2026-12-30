import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/widgets/home/layout_context.dart';

void main() {
  /// The four layout answers for a window of [size].
  Future<(bool, bool, bool, bool)> layoutOf(
      WidgetTester tester, Size size) async {
    late BuildContext context;
    await tester.pumpWidget(MediaQuery(
      data: MediaQueryData(size: size),
      child: Builder(builder: (BuildContext built) {
        context = built;
        return const SizedBox.shrink();
      }),
    ));
    return (
      context.isWideLayout,
      context.isCompactControls,
      context.isCompactWide,
      context.isCompactContacts,
    );
  }

  testWidgets('a window is wide above 600 px and compact below 680 px',
      (WidgetTester tester) async {
    // wide, compact controls, compact wide, compact contacts
    expect(await layoutOf(tester, const Size(1280, 800)),
        (true, false, false, false));
    expect(await layoutOf(tester, const Size(1280, 620)),
        (true, true, true, false));
    expect(await layoutOf(tester, const Size(400, 800)),
        (false, false, false, false));
    expect(await layoutOf(tester, const Size(400, 620)),
        (false, true, false, true));
  });

  testWidgets('the breakpoints themselves count as narrow and as regular',
      (WidgetTester tester) async {
    expect(await layoutOf(tester, const Size(600, 680)),
        (false, false, false, false));
    expect(await layoutOf(tester, const Size(600.5, 679.5)),
        (true, true, true, false));
    expect(await layoutOf(tester, const Size(600, 679.5)),
        (false, true, false, true));
  });

  testWidgets('a window too low for the controls under the contacts is short',
      (WidgetTester tester) async {
    Future<bool> isShortWide(Size size, {double keyboard = 0}) async {
      late bool short;
      await tester.pumpWidget(MediaQuery(
        data: MediaQueryData(
            size: size, viewInsets: EdgeInsets.only(bottom: keyboard)),
        child: Builder(builder: (BuildContext context) {
          short = context.isShortWide;
          return const SizedBox.shrink();
        }),
      ));
      return short;
    }

    expect(await isShortWide(const Size(520, 599.5)), isTrue);
    expect(await isShortWide(const Size(520, 600)), isFalse);
    expect(await isShortWide(const Size(519.5, 360)), isFalse);
    expect(await isShortWide(const Size(1280, 800), keyboard: 400), isFalse,
        reason: 'a tablet keeps its layout under the keyboard');
  });
}
