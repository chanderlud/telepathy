import 'dart:async';

import 'package:flutter/gestures.dart' show PointerDeviceKind;
import 'package:flutter/widgets.dart' hide Overlay;
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/overlay.dart';
import 'package:telepathy/models/overlay_config.dart';
import 'package:telepathy/screens/settings/sections/overlay/overlay_position_widget.dart';
import 'package:telepathy/screens/settings/sections/overlay/overlay_settings.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../../support/control_finders.dart';
import '../../../../support/fake_contact.dart';
import '../../../../support/test_page.dart';
import '../../../../widgets/home/support/layout_harness.dart';

/// Stands in for the native Windows overlay, which tests cannot load.
class _RecordingOverlay implements Overlay {
  final List<String> calls = <String>[];

  (int, int) resolution = (1920, 1080);

  @override
  (int, int) screenResolution() => resolution;

  @override
  Future<void> show_() async => calls.add('show');

  @override
  Future<void> hide_() async => calls.add('hide');

  /// Holds the next switch of the overlay until it is completed.
  Completer<void>? switching;

  @override
  Future<void> enable() async {
    await switching?.future;
    calls.add('enable');
  }

  @override
  Future<void> disable() async {
    await switching?.future;
    calls.add('disable');
  }

  @override
  Future<void> setFontHeight({required int height}) async =>
      calls.add('font height $height');

  @override
  Future<void> setBackgroundColor({required int backgroundColor}) async =>
      calls.add('background ${backgroundColor.toRadixString(16)}');

  @override
  Future<void> setFontColor({required int fontColor}) async =>
      calls.add('font ${fontColor.toRadixString(16)}');

  /// The last place and size the overlay was moved to, in screen pixels.
  ({int x, int y, int width, int height})? moved;

  @override
  Future<void> moveOverlay({
    required int x,
    required int y,
    required int width,
    required int height,
  }) async =>
      moved = (x: x, y: y, width: width, height: height);

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;

  @override
  Object? noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

/// The overlay section is shown only on Windows.
final TargetPlatformVariant _windows =
    TargetPlatformVariant.only(TargetPlatform.windows);

final FakeContact _ada =
    FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');

Future<NetworkSettingsController> _pumpOverlaySettings(
    WidgetTester tester, Overlay overlay, StateController calls,
    {double x = 24, double y = 24}) async {
  final NetworkSettingsController network =
      NetworkSettingsController(options: SharedPreferencesAsync())
        ..overlayConfig = OverlayConfig(
          enabled: true,
          x: x,
          y: y,
          width: 600,
          height: 38,
          fontFamily: 'Inconsolata',
          fontColor: const Color(0xFFFFFFFF),
          fontHeight: 36,
          backgroundColor: const Color(0xCC1E1B4B),
        );
  await pumpPageInShell(
    tester,
    const SingleChildScrollView(
      child: SizedBox(width: 650, child: OverlaySettings()),
    ),
    size: const Size(1280, 800),
    providers: [
      Provider<Overlay>.value(value: overlay),
      ChangeNotifierProvider<StateController>.value(value: calls),
      ChangeNotifierProvider<NetworkSettingsController>.value(value: network),
    ],
  );
  return network;
}

/// The rectangle that stands for the overlay, and the corner that resizes it.
final Finder _overlayBox = find.byWidgetPredicate((Widget widget) =>
    widget is MouseRegion && widget.cursor == SystemMouseCursors.move);
final Finder _resizeCorner = find.byWidgetPredicate((Widget widget) =>
    widget is MouseRegion &&
    widget.cursor == SystemMouseCursors.resizeDownRight);

/// Drags [handle] with the mouse, after scrolling it into view. The press is
/// near its top left, because half of the corner hangs over the edge of the
/// preview once the box reaches it.
Future<void> _drag(WidgetTester tester, Finder handle, Offset offset) async {
  await tester.ensureVisible(handle);
  await tester.pump();
  await tester.dragFrom(tester.getTopLeft(handle) + const Offset(4, 4), offset,
      kind: PointerDeviceKind.mouse);
  await tester.pump();
}

/// Accepts an incoming call from Ada the way the app does: the call is
/// pending until the backend reports it connected.
void _acceptCallFromAda(StateController calls) {
  calls.setStatus('Connecting');
  calls
    ..setPendingContact(_ada)
    ..handleConnectedEvent();
}

void main() {
  setUpAll(Harness.loadAppFont);

  setUp(() {
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });

  tearDown(() {
    SharedPreferencesAsyncPlatform.instance = null;
  });

  testWidgets('without a call the preview button shows and hides the overlay',
      (WidgetTester tester) async {
    final _RecordingOverlay overlay = _RecordingOverlay();
    await _pumpOverlaySettings(tester, overlay, StateController());

    await tester.tap(buttonOf(find.text('Show overlay')));
    await tester.pump();
    expect(overlay.calls, <String>['show']);

    await tester.tap(buttonOf(find.text('Hide overlay')));
    await tester.pump();
    expect(overlay.calls, <String>['show', 'hide']);
    expect(find.text('Show overlay'), findsOneWidget);
  }, variant: _windows);

  testWidgets(
      'a call accepted while the section is open keeps the preview button '
      'off the call overlay', (WidgetTester tester) async {
    final _RecordingOverlay overlay = _RecordingOverlay();
    final StateController calls = StateController();
    await _pumpOverlaySettings(tester, overlay, calls);
    await tester.tap(buttonOf(find.text('Show overlay')));
    await tester.pump();
    expect(overlay.calls, <String>['show']);

    _acceptCallFromAda(calls);
    await tester.pump();
    expect(calls.isCallActive, isTrue);

    await tester.tap(buttonOf(find.text('Hide overlay')));
    await tester.pump();
    expect(overlay.calls, <String>['show'],
        reason: 'the overlay now shows the live call');
    expect(tester.getSemantics(buttonOf(find.text('Hide overlay'))),
        isEnabledControl(false),
        reason: 'the refused press shows the button disabled');
  }, variant: _windows);

  testWidgets('during a call the preview button is disabled',
      (WidgetTester tester) async {
    final _RecordingOverlay overlay = _RecordingOverlay();
    final StateController calls = StateController();
    _acceptCallFromAda(calls);
    await _pumpOverlaySettings(tester, overlay, calls);

    final Finder preview = buttonOf(find.text('Show overlay'));
    expect(tester.getSemantics(preview), isEnabledControl(false));
    await tester.tap(preview);
    await tester.pump();
    expect(overlay.calls, isEmpty);
  }, variant: _windows);
  testWidgets('the overlay can be switched off and on again, and that is kept',
      (WidgetTester tester) async {
    final _RecordingOverlay overlay = _RecordingOverlay();
    final NetworkSettingsController network =
        await _pumpOverlaySettings(tester, overlay, StateController());

    await tester.tap(buttonOf(find.text('Disable overlay')));
    await tester.pumpAndSettle();
    expect(overlay.calls, <String>['disable']);
    expect(network.overlayConfig.enabled, isFalse);
    expect(await SharedPreferencesAsync().getBool('overlayEnabled'), isFalse);
    expect(tester.getSemantics(buttonOf(find.text('Show overlay'))),
        isEnabledControl(false),
        reason: 'an overlay that is off has no preview');

    await tester.tap(buttonOf(find.text('Enable overlay')));
    await tester.pumpAndSettle();
    expect(overlay.calls, <String>['disable', 'enable']);
    expect(network.overlayConfig.enabled, isTrue);
    expect(await SharedPreferencesAsync().getBool('overlayEnabled'), isTrue);
    expect(find.text('Show overlay'), findsOneWidget,
        reason: 'no call is on, so nothing is shown yet');
  }, variant: _windows);

  testWidgets('an overlay switched on during a call shows at once',
      (WidgetTester tester) async {
    final _RecordingOverlay overlay = _RecordingOverlay();
    final StateController calls = StateController();
    _acceptCallFromAda(calls);
    final NetworkSettingsController network =
        await _pumpOverlaySettings(tester, overlay, calls);
    network.overlayConfig.enabled = false;

    await tester.tap(buttonOf(find.text('Disable overlay')));
    await tester.pumpAndSettle();

    expect(overlay.calls, <String>['enable', 'show']);
    expect(find.text('Hide overlay'), findsOneWidget);
  }, variant: _windows);

  testWidgets('a switch the system finishes after the section closed is kept',
      (WidgetTester tester) async {
    final _RecordingOverlay overlay = _RecordingOverlay()
      ..switching = Completer<void>();
    final NetworkSettingsController network =
        await _pumpOverlaySettings(tester, overlay, StateController());

    await tester.tap(buttonOf(find.text('Disable overlay')));
    await tester.pump();
    await tester.pumpWidget(const SizedBox.shrink());
    overlay.switching!.complete();
    await tester.pumpAndSettle();

    expect(tester.takeException(), isNull);
    expect(overlay.calls, contains('disable'));
    expect(network.overlayConfig.enabled, isFalse);
    expect(await SharedPreferencesAsync().getBool('overlayEnabled'), isFalse);
  }, variant: _windows);

  testWidgets('the font size slider sets the size of the overlay and keeps it',
      (WidgetTester tester) async {
    final _RecordingOverlay overlay = _RecordingOverlay();
    final NetworkSettingsController network =
        await _pumpOverlaySettings(tester, overlay, StateController());

    final Rect slider = tester.getRect(findSlider());
    await tester
        .tapAt(Offset(slider.left + slider.width * 0.5, slider.center.dy));
    await tester.pumpAndSettle();

    expect(overlay.calls, <String>['font height 35']);
    expect(network.overlayConfig.fontHeight, 35);
    expect(await SharedPreferencesAsync().getInt('overlayFontHeight'), 35);
    expect(tester.widget<TpSlider>(find.byType(TpSlider)).value, 35,
        reason: 'the thumb follows');
  }, variant: _windows);

  testWidgets('dragging the box moves the overlay, and it stays on the screen',
      (WidgetTester tester) async {
    final _RecordingOverlay overlay = _RecordingOverlay();
    final NetworkSettingsController network =
        await _pumpOverlaySettings(tester, overlay, StateController());
    // The preview is as wide as the 1280 px page for a screen of 1920.
    const double scale = 1920 / 1280;

    await _drag(tester, _overlayBox, const Offset(50, 20));
    expect(overlay.moved!.x, closeTo(24 + 50 * scale, 3));
    expect(overlay.moved!.y, closeTo(24 + 20 * scale, 3));
    expect(overlay.moved!.width, closeTo(600, 1));
    expect(overlay.moved!.height, closeTo(38, 1));
    expect(network.overlayConfig.x, closeTo(overlay.moved!.x, 1));
    expect(network.overlayConfig.y, closeTo(overlay.moved!.y, 1));
    // The app can be closed while the section is open.
    expect(await SharedPreferencesAsync().getDouble('overlayX'),
        closeTo(overlay.moved!.x, 1));

    await _drag(tester, _overlayBox, const Offset(3000, 3000));
    expect(overlay.moved!.x, closeTo(1920 - 600, 1));
    expect(overlay.moved!.y, closeTo(1080 - 38, 1));

    await _drag(tester, _overlayBox, const Offset(-3000, -3000));
    expect(overlay.moved!.x, 0);
    expect(overlay.moved!.y, 0);
  }, variant: _windows);

  testWidgets('a drag the system cuts short is stored as far as it went',
      (WidgetTester tester) async {
    final _RecordingOverlay overlay = _RecordingOverlay();
    await _pumpOverlaySettings(tester, overlay, StateController());
    await tester.ensureVisible(_overlayBox);
    final TestGesture drag = await tester.startGesture(
        tester.getTopLeft(_overlayBox) + const Offset(4, 4),
        kind: PointerDeviceKind.mouse);
    await drag.moveBy(const Offset(30, 10));
    await drag.moveBy(const Offset(30, 10));
    await tester.pump();

    await drag.cancel();
    await tester.pump();

    expect(overlay.moved!.x, greaterThan(24));
    expect(await SharedPreferencesAsync().getDouble('overlayX'),
        closeTo(overlay.moved!.x, 1));
  }, variant: _windows);

  testWidgets('dragging the corner resizes the overlay between its limits',
      (WidgetTester tester) async {
    final _RecordingOverlay overlay = _RecordingOverlay();
    await _pumpOverlaySettings(tester, overlay, StateController());
    const double scale = 1920 / 1280;

    await _drag(tester, _resizeCorner, const Offset(40, 30));
    expect(overlay.moved!.width, closeTo(600 + 40 * scale, 3));
    expect(overlay.moved!.height, closeTo(38 + 30 * scale, 3));
    expect(overlay.moved!.x, closeTo(24, 1));
    expect(await SharedPreferencesAsync().getDouble('overlayWidth'),
        closeTo(overlay.moved!.width, 1));

    await _drag(tester, _resizeCorner, const Offset(3000, 3000));
    expect(overlay.moved!.width, closeTo(1920 - 24, 2));
    expect(overlay.moved!.height, closeTo(1080 - 24, 2));

    await _drag(tester, _resizeCorner, const Offset(-3000, -3000));
    expect(overlay.moved!.width, closeTo(10 * scale, 1),
        reason: 'the box keeps 10 px of the preview to be grabbed by');
    expect(overlay.moved!.height, closeTo(10 * scale, 1));
  }, variant: _windows);

  testWidgets('an overlay stored outside the screen can be dragged back',
      (WidgetTester tester) async {
    final _RecordingOverlay overlay = _RecordingOverlay();
    // Left behind by a larger monitor.
    await _pumpOverlaySettings(tester, overlay, StateController(),
        x: 3200, y: 1900);

    final Rect preview = tester.getRect(
        find.ancestor(of: _overlayBox, matching: find.byType(Stack)).first);
    final Rect box = tester.getRect(_overlayBox);
    expect(preview.contains(box.topLeft), isTrue,
        reason: 'the box is where the pointer can reach it');
    expect(preview.contains(box.center), isTrue);

    await _drag(tester, _overlayBox, const Offset(-20, -10));
    expect(overlay.moved!.x, lessThan(1920 - 600));
    expect(overlay.moved!.y, lessThan(1080 - 38));
  }, variant: _windows);

  testWidgets('a box dragged or resized a little past an edge stops at it',
      (WidgetTester tester) async {
    final _RecordingOverlay overlay = _RecordingOverlay();
    final NetworkSettingsController network =
        await _pumpOverlaySettings(tester, overlay, StateController());

    // Far enough for the right and bottom sides to cross, with the top left
    // corner still inside.
    await _drag(tester, _overlayBox, const Offset(870, 690));
    expect(overlay.moved!.x, closeTo(1920 - 600, 2));
    expect(overlay.moved!.y, closeTo(1080 - 38, 2));

    await _drag(tester, _overlayBox, const Offset(-3000, -3000));
    await _drag(tester, _overlayBox, const Offset(300, 200));
    await _drag(tester, _resizeCorner, const Offset(600, 520));
    expect(overlay.moved!.width, closeTo(1920 - overlay.moved!.x, 2));
    expect(overlay.moved!.height, closeTo(1080 - overlay.moved!.y, 2));
    expect(network.overlayConfig.width, closeTo(overlay.moved!.width, 1));
    expect(network.overlayConfig.height, closeTo(overlay.moved!.height, 1));
  }, variant: _windows);

  testWidgets('the box is drawn where the overlay is at its smallest',
      (WidgetTester tester) async {
    final _RecordingOverlay overlay = _RecordingOverlay();
    await _pumpOverlaySettings(tester, overlay, StateController());

    await _drag(tester, _overlayBox, const Offset(-3000, -3000));
    await _drag(tester, _resizeCorner, const Offset(-3000, -3000));

    expect(tester.getSize(_overlayBox), const Size(10, 10));
    final Rect preview = tester.getRect(
        find.ancestor(of: _overlayBox, matching: find.byType(Stack)).first);
    // The box has a border of 2 px around the part that is measured here.
    expect(
        tester.getTopLeft(_overlayBox), preview.topLeft + const Offset(2, 2));

    // Its top left part is clear of the corner, so it can still be moved.
    await tester.dragFrom(tester.getTopLeft(_overlayBox) + const Offset(1, 1),
        const Offset(50, 40),
        kind: PointerDeviceKind.mouse);
    await tester.pump();
    expect(tester.getSize(_overlayBox), const Size(10, 10));
    expect(tester.getTopLeft(_overlayBox).dx, greaterThan(preview.left + 40));
  }, variant: _windows);

  testWidgets('a color picked for the overlay reaches it and is kept',
      (WidgetTester tester) async {
    final _RecordingOverlay overlay = _RecordingOverlay();
    final NetworkSettingsController network =
        await _pumpOverlaySettings(tester, overlay, StateController());

    Future<void> pick(int button, String hex) async {
      await tester.tap(buttonOf(find.text('Change')).at(button));
      await tester.pumpAndSettle();
      await tester.enterText(find.byType(EditableText), hex);
      await tester.pump();
      await tester.tap(buttonOf(find.text('Close')));
      await tester.pumpAndSettle();
    }

    await pick(0, '#805538E5');
    expect(overlay.calls, <String>['background 805538e5']);
    expect(network.overlayConfig.backgroundColor, const Color(0x805538E5));
    expect(await SharedPreferencesAsync().getInt('overlayBackgroundColor'),
        0x805538E5);
    final DecoratedBox preview = tester.widget<DecoratedBox>(find
        .ancestor(of: _overlayBox, matching: find.byType(DecoratedBox))
        .first);
    expect(
        (preview.decoration as BoxDecoration).color, const Color(0x805538E5));

    await pick(1, '#FF112233');
    expect(overlay.calls.last, 'font ff112233');
    expect(network.overlayConfig.fontColor, const Color(0xFF112233));
    expect(
        await SharedPreferencesAsync().getInt('overlayFontColor'), 0xFF112233);

    // Each dialog opens again on the color that was picked in it.
    await tester.tap(buttonOf(find.text('Change')).at(0));
    await tester.pumpAndSettle();
    expect(find.text('#805538E5'), findsOneWidget);
    await tester.tap(buttonOf(find.text('Close')));
    await tester.pumpAndSettle();
    await tester.tap(buttonOf(find.text('Change')).at(1));
    await tester.pumpAndSettle();
    expect(find.text('#FF112233'), findsOneWidget);
  }, variant: _windows);

  testWidgets('closing the section hides a preview and keeps where the box is',
      (WidgetTester tester) async {
    final _RecordingOverlay overlay = _RecordingOverlay();
    await _pumpOverlaySettings(tester, overlay, StateController());
    await tester.tap(buttonOf(find.text('Show overlay')));
    await tester.pump();
    await _drag(tester, _overlayBox, const Offset(50, 20));

    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pumpAndSettle();

    expect(overlay.calls, <String>['show', 'hide']);
    expect(await SharedPreferencesAsync().getDouble('overlayX'),
        closeTo(overlay.moved!.x, 1));
    expect(await SharedPreferencesAsync().getDouble('overlayY'),
        closeTo(overlay.moved!.y, 1));
  }, variant: _windows);

  testWidgets('closing the section during a call leaves the overlay showing',
      (WidgetTester tester) async {
    final _RecordingOverlay overlay = _RecordingOverlay();
    final StateController calls = StateController();
    _acceptCallFromAda(calls);
    await _pumpOverlaySettings(tester, overlay, calls);

    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pumpAndSettle();

    expect(overlay.calls, isEmpty);
  }, variant: _windows);

  for (final (int, int) resolution in <(int, int)>[(0, 1080), (1920, 0)]) {
    testWidgets('a screen reported as $resolution has no box to drag',
        (WidgetTester tester) async {
      final _RecordingOverlay overlay = _RecordingOverlay()
        ..resolution = resolution;
      await _pumpOverlaySettings(tester, overlay, StateController());

      expect(find.byType(OverlayPositionWidget), findsNothing);
      expect(find.text('Font Size'), findsOneWidget);
      expect(tester.takeException(), isNull);
    }, variant: _windows);
  }
}
