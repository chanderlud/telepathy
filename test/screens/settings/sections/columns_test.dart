import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/screens/settings/sections/audio/audio_settings.dart';
import 'package:telepathy/screens/settings/sections/general.dart';
import 'package:telepathy/screens/settings/sections/networking/networking.dart';
import 'package:telepathy/screens/settings/sections/screenshare_settings.dart';

import '../../../support/mock_app.dart';
import '../../../support/test_page.dart';

/// The two fields of each section that share a row where there is room.
void main() {
  final Map<String, (Widget Function(BoxConstraints), String, String)>
      sections = <String, (Widget Function(BoxConstraints), String, String)>{
    'audio': (
      (BoxConstraints box) => AudioSettings(constraints: box),
      'Input Device',
      'Output Device'
    ),
    'networking': (
      (BoxConstraints box) => NetworkSettingsSection(constraints: box),
      'Bind Addresses',
      'Listen Port'
    ),
    'screenshare': (
      (BoxConstraints box) => ScreenshareSettings(constraints: box),
      'Encoder',
      'Capture Device'
    ),
  };

  for (final MapEntry(key: name, value: (section, first, second))
      in sections.entries) {
    testWidgets('the $name section has two columns from 650 px on',
        (WidgetTester tester) async {
      final MockApp app = await MockApp.create('empty');
      Future<(Rect, Rect)> fields(double width) async {
        final BoxConstraints box =
            BoxConstraints(maxWidth: width, maxHeight: 2000);
        await app.pump(
          tester,
          size: const Size(1000, 2000),
          home: TestPage(
            child: Align(
              alignment: Alignment.topLeft,
              child: SizedBox(
                key: ValueKey<double>(width),
                width: width,
                child: section(box),
              ),
            ),
          ),
        );
        return (
          tester.getRect(find.bySemanticsLabel(first).first),
          tester.getRect(find.bySemanticsLabel(second).first),
        );
      }

      var (Rect left, Rect right) = await fields(650);
      expect(left.top, right.top);
      expect(left.width, 315);
      expect(right.right, 650, reason: 'both together fill the page');

      (left, right) = await fields(649);
      expect(right.top, greaterThan(left.bottom));
      expect(left.width, 649);
      await tester.pumpWidget(const SizedBox());
      await tester.pump(const Duration(seconds: 3));
    });
  }

  testWidgets('the general section keeps its color field at half the width',
      (WidgetTester tester) async {
    final MockApp app = await MockApp.create('empty');
    for (final (double width, double field) in <(double, double)>[
      (650, 315),
      (649, 649),
    ]) {
      await app.pump(
        tester,
        home: TestPage(
          child: Align(
            alignment: Alignment.topLeft,
            child: SizedBox(
              key: ValueKey<double>(width),
              width: width,
              child:
                  GeneralSettings(constraints: BoxConstraints(maxWidth: width)),
            ),
          ),
        ),
      );
      expect(tester.getSize(find.bySemanticsLabel('Primary Color').first).width,
          field);
    }
  });
}
