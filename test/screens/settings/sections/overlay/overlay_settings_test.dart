import 'package:flutter/widgets.dart' hide Overlay;
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/overlay.dart';
import 'package:telepathy/models/overlay_config.dart';
import 'package:telepathy/screens/settings/sections/overlay/overlay_settings.dart';

import '../../../../support/control_finders.dart';
import '../../../../support/fake_contact.dart';
import '../../../../support/test_page.dart';
import '../../../../widgets/home/support/layout_harness.dart';

/// The in-call overlay is a native Windows window owned by the Rust core,
/// which tests cannot load; this stand-in records what the section asks of
/// it.
class _RecordingOverlay implements Overlay {
  final List<String> calls = <String>[];

  @override
  (int, int) screenResolution() => (1920, 1080);

  @override
  Future<void> show_() async => calls.add('show');

  @override
  Future<void> hide_() async => calls.add('hide');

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

Future<void> _pumpOverlaySettings(
    WidgetTester tester, Overlay overlay, StateController calls) async {
  final NetworkSettingsController network =
      NetworkSettingsController(options: SharedPreferencesAsync())
        ..overlayConfig = OverlayConfig(
          enabled: true,
          x: 24,
          y: 24,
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
}
