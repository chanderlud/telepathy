@Tags(<String>['golden'])
library;

import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/components/tp_color_picker.dart';
import 'package:telepathy/ui/components/tp_dialog.dart';
import 'package:telepathy/ui/components/tp_toast.dart';
import 'package:telepathy/ui/ui.dart';

import '../../support.dart';

Future<void> _loadNunito() async {
  final FontLoader loader = FontLoader('Nunito');
  for (final String name in const <String>[
    'Nunito-Regular.ttf',
    'Nunito-Medium.ttf',
    'Nunito-SemiBold.ttf',
    'Nunito-Bold.ttf',
  ]) {
    final Uint8List bytes =
        await File('assets/fonts/nunito/$name').readAsBytes();
    loader.addFont(Future<ByteData>.value(bytes.buffer.asByteData()));
  }
  await loader.load();
}

/// Stand-in action buttons; the real TpButton is built separately and the
/// dialog only lays its actions out.
Widget _action(BuildContext context, String label, {bool primary = false}) {
  final TpThemeData theme = context.tp;
  return TpPressable(
    onPressed: () => Navigator.of(context).pop(),
    child: DecoratedBox(
      decoration: BoxDecoration(
        color: primary ? theme.colors.accent : null,
        borderRadius: BorderRadius.circular(theme.radii.lg),
      ),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 24, vertical: 10),
        child: Text(label, style: theme.type.strong),
      ),
    ),
  );
}

class _AutoOpen extends StatefulWidget {
  const _AutoOpen({required this.builder});

  final WidgetBuilder builder;

  @override
  State<_AutoOpen> createState() => _AutoOpenState();
}

class _AutoOpenState extends State<_AutoOpen> {
  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      showTpDialog<void>(context: context, builder: widget.builder);
    });
  }

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    return Padding(
      padding: const EdgeInsets.all(20),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Text('Contacts', style: theme.type.heading),
          const SizedBox(height: 12),
          for (final String name in const <String>[
            'Ada Lovelace',
            'Grace Hopper',
            'Alan Turing',
          ])
            Container(
              margin: const EdgeInsets.only(bottom: 6),
              padding: const EdgeInsets.all(12),
              decoration: BoxDecoration(
                color: theme.colors.bgPanel,
                borderRadius: BorderRadius.circular(theme.radii.lg),
              ),
              child: Text(name, style: theme.type.large),
            ),
        ],
      ),
    );
  }
}

Future<void> _pumpScene(WidgetTester tester, Size size, Widget home,
    {bool toastHost = false}) async {
  await tester.binding.setSurfaceSize(size);
  addTearDown(() => tester.binding.setSurfaceSize(null));
  await tester.pumpWidget(tpTestApp(home: home, toastHost: toastHost));
  await tester.pumpAndSettle();
}

void main() {
  setUpAll(_loadNunito);

  testWidgets('confirm dialog', (WidgetTester tester) async {
    await _pumpScene(
      tester,
      const Size(800, 500),
      _AutoOpen(
        builder: (BuildContext context) => TpDialog(
          title: const Text('Remove Ada Lovelace?'),
          content: const Text(
              'You will stop seeing Ada’s presence and won’t be able to call her until you add her again.'),
          actions: <Widget>[
            _action(context, 'Cancel'),
            _action(context, 'Remove', primary: true),
          ],
        ),
      ),
    );
    await expectLater(find.byType(WidgetsApp),
        matchesGoldenFile('goldens/dialog_confirm.png'));
  });

  testWidgets('long scrolling dialog', (WidgetTester tester) async {
    await _pumpScene(
      tester,
      const Size(800, 420),
      _AutoOpen(
        builder: (BuildContext context) => TpDialog(
          title: const Text('What’s new in Telepathy 2.10'),
          content: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              for (final String line in const <String>[
                'Rooms reconnect automatically after a relay change.',
                'Screenshare negotiates the decoder before the first frame.',
                'Noise suppression keeps working when the input device changes.',
                'Contacts show whether a session is direct or relayed.',
                'Overlay colors now support transparency.',
                'Faster startup on Windows.',
                'Fixed a crash when pasting very long peer IDs.',
                'Improved keyboard navigation in settings.',
                'Lower CPU use while idle in a call.',
                'Updated translations: Deutsch, Español, 日本語.',
              ])
                Padding(
                  padding: const EdgeInsets.only(bottom: 8),
                  child: Text('• $line'),
                ),
            ],
          ),
          actions: <Widget>[_action(context, 'Close', primary: true)],
        ),
      ),
    );
    await expectLater(
        find.byType(WidgetsApp), matchesGoldenFile('goldens/dialog_long.png'));
  });

  testWidgets('toasts', (WidgetTester tester) async {
    await _pumpScene(
      tester,
      const Size(800, 300),
      Builder(
        builder: (BuildContext context) => Center(
          child: TpPressable(
            onPressed: () => TpToast.show(
                context, 'Could not reach relay usw1-1. Retrying in 5 seconds.',
                tone: TpToastTone.danger, duration: const Duration(minutes: 1)),
            child: const Padding(
              padding: EdgeInsets.all(12),
              child: Text('Trigger'),
            ),
          ),
        ),
      ),
      toastHost: true,
    );
    await tester.tap(find.text('Trigger'));
    await tester.pumpAndSettle(const Duration(milliseconds: 50));
    await expectLater(
        find.byType(WidgetsApp), matchesGoldenFile('goldens/toast_danger.png'));
    await tester.tap(find.textContaining('Could not reach relay'));
    await tester.pumpAndSettle();
  });

  for (final (String name, Color color) in const <(String, Color)>[
    ('accent', Color(0xFF5538E5)),
    ('translucent_orange', Color(0x80FF8800)),
  ]) {
    testWidgets('color picker $name', (WidgetTester tester) async {
      await _pumpScene(
        tester,
        const Size(600, 560),
        _AutoOpen(
          builder: (BuildContext context) => TpDialog(
            title: const Text('Pick a color'),
            content: TpColorPicker(
              pickerColor: color,
              onColorChanged: (_) {},
            ),
            actions: <Widget>[_action(context, 'Close', primary: true)],
          ),
        ),
      );
      await expectLater(find.byType(WidgetsApp),
          matchesGoldenFile('goldens/color_picker_$name.png'));
    });
  }
}
