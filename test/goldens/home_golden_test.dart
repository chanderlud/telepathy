import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'support/golden_app.dart';

/// Home screen goldens: every mock scenario at a wide desktop window and a
/// narrow phone-sized window, plus pointer and keyboard states.
void main() {
  const Map<String, Size> sizes = <String, Size>{
    '1280x800': wideCanvas,
    '400x800': narrowCanvas,
  };

  for (final String scenario in const <String>[
    'demo',
    'room-active',
    'empty'
  ]) {
    for (final MapEntry<String, Size> size in sizes.entries) {
      goldenTest('home, $scenario scenario, ${size.key}',
          (WidgetTester tester) async {
        final GoldenApp app = await GoldenApp.create(scenario);
        await app.pump(tester, size: size.value);
        await expectGolden(tester, 'home_${scenario}_${size.key}');
      });
    }
  }

  goldenTest('home, demo scenario, 400x800 on Android density',
      (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester, size: narrowCanvas);
    await expectGolden(tester, 'home_demo_400x800_android');
  }, platform: TargetPlatform.android);

  goldenTest('home, hovered contact row', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    await hover(tester, find.text('Ada Lovelace'));
    // Hovering swaps the avatar to the edit icon.
    expect(svgAsset('Edit.svg'), findsOneWidget);
    await expectGolden(tester, 'home_demo_hover_contact');
  });

  goldenTest('home, hovered room row', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    await hover(tester, find.text('Weekend Gaming'));
    expect(svgAsset('Edit.svg'), findsOneWidget);
    await expectGolden(tester, 'home_demo_hover_room');
  });

  goldenTest('home, keyboard focus on the add button',
      (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await settle(tester, steps: 3);
    expect(FocusManager.instance.highlightMode, FocusHighlightMode.traditional);
    // The first Tab stop is the add-contact button next to the title.
    expect(
        Focus.of(tester.element(svgAsset('Plus.svg'))).hasPrimaryFocus, isTrue);
    await expectGolden(tester, 'home_demo_keyboard_focus');
  });

  goldenTest('home, room details copied snackbar', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    // The OS clipboard is the one external service here; record what the
    // app writes to it.
    final List<String> copied = <String>[];
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        SystemChannels.platform, (MethodCall call) async {
      if (call.method == 'Clipboard.setData') {
        copied
            .add((call.arguments as Map<Object?, Object?>)['text']! as String);
      }
      return null;
    });
    addTearDown(() => tester.binding.defaultBinaryMessenger
        .setMockMethodCallHandler(SystemChannels.platform, null));
    await app.pump(tester);
    await tester.tap(svgAsset('Copy.svg').first);
    await settle(tester, steps: 4);
    final String weekendGaming = app.profiles.rooms.values
        .firstWhere((room) => room.nickname == 'Weekend Gaming')
        .toShareableFormat();
    expect(copied, <String>[weekendGaming]);
    expect(find.text('Room details copied'), findsOneWidget);
    await expectGolden(tester, 'home_demo_snackbar');
    // Let the one-second snackbar time out so no timer outlives the test.
    await settle(tester, steps: 20);
    expect(find.text('Room details copied'), findsNothing);
  });
}
