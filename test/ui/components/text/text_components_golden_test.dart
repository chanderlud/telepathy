@Tags(<String>['golden'])
library;

import 'package:flutter/gestures.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/components/tp_context_menu.dart';
import 'package:telepathy/ui/components/tp_select.dart';
import 'package:telepathy/ui/components/tp_selectable_text.dart';
import 'package:telepathy/ui/components/tp_text_field.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../support/app_shell_harness.dart';
import '../../../widgets/home/support/layout_harness.dart';
import 'support/clipboard.dart';

const Key _scene = Key('scene');

/// Pumps [child] on the app background inside the production shell, at
/// 2x so the goldens show anti-aliasing and 1 px lines clearly.
Future<void> _pumpScene(WidgetTester tester, Widget child,
    {Size size = const Size(420, 300)}) async {
  tester.view.devicePixelRatio = 2;
  tester.view.physicalSize = size * 2;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(RepaintBoundary(
    key: _scene,
    // Pages will provide the app text style once the shell is a
    // WidgetsApp; until then the scene sets it, as Scaffold did.
    child: buildInShell(Builder(
      builder: (BuildContext context) => ColoredBox(
        color: context.tp.colors.bgApp,
        child: DefaultTextStyle(
          style: context.tp.type.base,
          child: child,
        ),
      ),
    )),
  ));
  // SVG decoding runs outside the fake clock.
  await tester
      .runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
  await tester.pumpAndSettle();
}

Future<void> _expectGolden(String name) =>
    expectLater(find.byKey(_scene), matchesGoldenFile('goldens/$name.png'));

Widget _column(List<Widget> children) => Padding(
      padding: const EdgeInsets.all(20),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        mainAxisSize: MainAxisSize.min,
        children: <Widget>[
          for (final Widget child in children) ...<Widget>[
            child,
            const SizedBox(height: 18),
          ],
        ],
      ),
    );

void main() {
  setUpAll(() async {
    await Harness.loadAppFont();
    // The shell is still a MaterialApp; keep its debug ribbon out of the
    // images.
    WidgetsApp.debugAllowBannerOverride = false;
  });
  tearDownAll(() => WidgetsApp.debugAllowBannerOverride = true);

  testWidgets('outlined field states', (tester) async {
    final FocusNode focused = FocusNode();
    addTearDown(focused.dispose);
    await _pumpScene(
      tester,
      _column(<Widget>[
        const TpTextField(label: 'Nickname'),
        TpTextField(
            label: 'Peer ID',
            hint: 'string encoded peer ID',
            focusNode: focused),
        TpTextField(
            label: 'Room name',
            controller: TextEditingController(text: 'Zoë’s den')),
        TpTextField(
            key: const Key('error'),
            label: 'Listen Port',
            controller: TextEditingController(text: '70000'),
            errorText: 'Port must be between 1 and 65535'),
        TpTextField(
            label: 'DNS Endpoint',
            enabled: false,
            controller: TextEditingController(text: '1.1.1.1:53')),
        const TpTextField(label: 'Bind Addresses', enabled: false),
      ]),
      size: const Size(360, 470),
    );
    focused.requestFocus();
    await tester.pumpAndSettle();
    await _expectGolden('text_field_outlined_states');

    // Hovering an errored field darkens its outline and label.
    final TestGesture mouse =
        await tester.createGesture(kind: PointerDeviceKind.mouse);
    addTearDown(mouse.removePointer);
    await mouse.addPointer(
        location: tester.getCenter(find.byKey(const Key('error'))));
    await tester.pumpAndSettle();
    await _expectGolden('text_field_outlined_error_hovered');
  });

  testWidgets('multi-line outlined and bare fields', (tester) async {
    await _pumpScene(
      tester,
      Builder(builder: (BuildContext context) {
        final TpThemeData theme = context.tp;
        return _column(<Widget>[
          TpTextField(
            label: 'Relay URLs',
            maxLines: 4,
            controller: TextEditingController(
                text: 'https://relay-eu.telepathy.chat\n'
                    'https://relay-us.telepathy.chat'),
          ),
          // The chat composer: a bare field inside its own container.
          Container(
            decoration: BoxDecoration(
              color: theme.colors.bgRaised,
              borderRadius: BorderRadius.circular(theme.radii.lg),
              border: Border.all(color: theme.colors.borderStrong),
            ),
            padding: const EdgeInsets.symmetric(horizontal: 12),
            child: TpTextField.bare(
              hint: 'Message',
              maxLines: 4,
              minLines: 1,
              controller: TextEditingController(
                  text: 'Running five minutes late\n'
                      'Start the call without me — I’ll join from my phone.'),
            ),
          ),
          Container(
            height: 50,
            decoration: BoxDecoration(
              color: theme.colors.bgRaised,
              borderRadius: BorderRadius.circular(theme.radii.lg),
              border: Border.all(color: theme.colors.borderMuted),
            ),
            padding: const EdgeInsets.symmetric(horizontal: 12),
            child: const Row(children: <Widget>[
              Flexible(
                  child:
                      TpTextField.bare(hint: 'Chat disabled', enabled: false)),
            ]),
          ),
        ]);
      }),
      size: const Size(360, 360),
    );
    await _expectGolden('text_field_multiline_and_bare');
  });

  testWidgets('right-click menu on a desktop field', (tester) async {
    final MockClipboard clipboard = MockClipboard(tester, text: 'paste me');
    addTearDown(clipboard.dispose);
    final TextEditingController controller =
        TextEditingController(text: 'alice@telepathy.chat');
    await _pumpScene(
      tester,
      _column(<Widget>[
        TpTextField(label: 'Peer ID', controller: controller),
      ]),
      size: const Size(360, 260),
    );
    final Offset word =
        tester.getTopLeft(find.byType(EditableText)) + const Offset(20, 12);
    await tester.tapAt(word,
        buttons: kSecondaryButton, kind: PointerDeviceKind.mouse);
    await tester.pumpAndSettle();
    await _expectGolden('text_field_context_menu');
  }, variant: TargetPlatformVariant.only(TargetPlatform.linux));

  testWidgets('touch selection handles and toolbar', (tester) async {
    final MockClipboard clipboard = MockClipboard(tester, text: 'paste me');
    addTearDown(clipboard.dispose);
    final TextEditingController controller =
        TextEditingController(text: 'meet at Café Ünter 9pm');
    await _pumpScene(
      tester,
      Padding(
        padding: const EdgeInsets.only(top: 90),
        child: _column(<Widget>[
          TpTextField(label: 'Note', controller: controller),
        ]),
      ),
      size: const Size(360, 260),
    );
    final Offset start = tester.getTopLeft(find.byType(EditableText));
    await tester.longPressAt(start + const Offset(80, 12));
    await tester.pumpAndSettle();
    await _expectGolden('text_field_touch_selection');
  }, variant: TargetPlatformVariant.only(TargetPlatform.android));

  testWidgets('context menu at a pointer position', (tester) async {
    await _pumpScene(
      tester,
      Builder(builder: (BuildContext context) {
        return GestureDetector(
          key: const Key('target'),
          behavior: HitTestBehavior.opaque,
          onSecondaryTapUp: (TapUpDetails details) {
            showTpContextMenu(
              context: context,
              globalPosition: details.globalPosition,
              menuChildren: <Widget>[
                TpMenuItem(label: 'Copy', onPressed: () {}),
                TpMenuItem(label: 'View in Folder', onPressed: () {}),
                const TpMenuItem(label: 'Open with…'),
                const TpMenuDivider(),
                TpMenuItem(
                    label: 'Delete', destructive: true, onPressed: () {}),
              ],
            );
          },
          child: const SizedBox.expand(),
        );
      }),
      size: const Size(360, 260),
    );
    final TestGesture mouse = await tester.createGesture(
        kind: PointerDeviceKind.mouse, buttons: kSecondaryButton);
    addTearDown(mouse.removePointer);
    await mouse.addPointer(location: const Offset(60, 40));
    await mouse.down(const Offset(60, 40));
    await mouse.up();
    await tester.pumpAndSettle();
    await mouse.moveTo(tester.getCenter(find.text('View in Folder')));
    await tester.pumpAndSettle();
    await _expectGolden('context_menu_hovered');
  });

  testWidgets('select closed, disabled, and open', (tester) async {
    const List<TpSelectItem<String>> devices = <TpSelectItem<String>>[
      TpSelectItem(value: 'default', label: 'Default'),
      TpSelectItem(value: 'yeti', label: 'Blue Yeti USB Microphone'),
      TpSelectItem(value: 'cam', label: 'HD Pro Webcam C920'),
      TpSelectItem(value: 'hdmi', label: 'HDMI Audio (LG UltraFine)'),
    ];
    await _pumpScene(
      tester,
      Padding(
        padding: const EdgeInsets.all(20),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            TpSelect<String>(
              key: const Key('open'),
              label: 'Input Device',
              width: 280,
              items: devices,
              value: 'yeti',
              onSelected: (_) {},
            ),
            const SizedBox(height: 200),
            Row(children: <Widget>[
              TpSelect<String>(
                label: 'Encoder',
                items: const <TpSelectItem<String>>[
                  TpSelectItem(value: 'h264', label: 'H.264'),
                ],
                value: 'h264',
                enabled: false,
                onSelected: (_) {},
              ),
              const SizedBox(width: 12),
              TpSelect<String>(
                label: 'Capture Device',
                width: 160,
                items: devices,
                value: null,
                onSelected: (_) {},
              ),
            ]),
          ],
        ),
      ),
      size: const Size(420, 360),
    );
    await _expectGolden('select_closed');

    final TestGesture mouse =
        await tester.createGesture(kind: PointerDeviceKind.mouse);
    addTearDown(mouse.removePointer);
    await mouse.addPointer(location: Offset.zero);
    await mouse.moveTo(tester.getCenter(find.byKey(const Key('open'))));
    await mouse.down(tester.getCenter(find.byKey(const Key('open'))));
    await mouse.up();
    await tester.pumpAndSettle();
    await tester
        .runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
    await tester.pumpAndSettle();
    await mouse.moveTo(tester.getCenter(find.text('HD Pro Webcam C920')));
    await tester.pumpAndSettle();
    await _expectGolden('select_open_hovered');
  }, variant: TargetPlatformVariant.only(TargetPlatform.linux));

  testWidgets('selectable text with a selection and menu', (tester) async {
    await _pumpScene(
      tester,
      Builder(builder: (BuildContext context) {
        final TpThemeData theme = context.tp;
        return Padding(
          padding: const EdgeInsets.all(20),
          child: Align(
            alignment: Alignment.topLeft,
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
              decoration: BoxDecoration(
                color: theme.colors.bgRaised,
                borderRadius: BorderRadius.circular(theme.radii.lg),
              ),
              child: const TpSelectableText(
                  'Ünïcødé works: déjà vu, Øresund, and naïve café'),
            ),
          ),
        );
      }),
      size: const Size(360, 240),
    );
    final Finder text = find.byType(TpSelectableText);
    final TestGesture mouse =
        await tester.createGesture(kind: PointerDeviceKind.mouse);
    addTearDown(mouse.removePointer);
    await mouse.down(tester.getTopLeft(text) + const Offset(2, 8));
    await tester.pump();
    await mouse.moveTo(tester.getTopLeft(text) + const Offset(140, 8));
    await tester.pump();
    await mouse.up();
    await tester.pumpAndSettle();
    await tester.tapAt(tester.getTopLeft(text) + const Offset(60, 8),
        buttons: kSecondaryButton, kind: PointerDeviceKind.mouse);
    await tester.pumpAndSettle();
    await _expectGolden('selectable_text_menu');
  }, variant: TargetPlatformVariant.only(TargetPlatform.linux));
}
