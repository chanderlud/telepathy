import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/widgets/dialogs.dart';
import 'package:telepathy/core/updates/update_dialog.dart';
import 'package:telepathy/core/calls/accept_call_prompt.dart';
import 'package:telepathy/core/updates/update_checker.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:url_launcher_platform_interface/link.dart';
import 'package:url_launcher_platform_interface/url_launcher_platform_interface.dart';

import '../support/app_shell_harness.dart';
import '../support/fake_contact.dart';
import '../support/test_page.dart';

/// Stands in for the system browser and records what it is asked to open.
class _Browser extends UrlLauncherPlatform {
  final List<String> opened = <String>[];

  @override
  LinkDelegate? get linkDelegate => null;

  @override
  Future<bool> launchUrl(String url, LaunchOptions options) async {
    opened.add(url);
    return true;
  }
}

/// Pumps a plain home page and returns a context on the app's navigator.
Future<BuildContext> _pumpHome(WidgetTester tester) async {
  final navigatorKey = GlobalKey<NavigatorState>();
  await pumpInShell(
    tester,
    const TestPage(child: Text('Telepathy home')),
    navigatorKey: navigatorKey,
  );
  return navigatorKey.currentContext!;
}

/// The fill of the [TpButton] labelled [label].
Color? _buttonFill(WidgetTester tester, String label) {
  final decorations = tester
      .widgetList<DecoratedBox>(find.descendant(
        of: find.widgetWithText(TpButton, label),
        matching: find.byType(DecoratedBox),
      ))
      // Foreground boxes are hover and press tints layered over the fill.
      .where((box) => box.position == DecorationPosition.background)
      .map((box) => box.decoration)
      .whereType<BoxDecoration>()
      .where((decoration) => decoration.color != null);
  return decorations.single.color;
}

void main() {
  testWidgets('error dialog shows its message and closes from Close or Esc',
      (WidgetTester tester) async {
    final context = await _pumpHome(tester);

    showErrorDialog(context, 'Message Send Failed',
        'Zoë is offline — the message to «Łukasz» could not be delivered.');
    await tester.pumpAndSettle();
    expect(find.byType(TpDialog), findsOneWidget);
    expect(find.text('Message Send Failed'), findsOneWidget);
    expect(
        find.text(
            'Zoë is offline — the message to «Łukasz» could not be delivered.'),
        findsOneWidget);

    await tester.tap(find.widgetWithText(TpButton, 'Close'));
    await tester.pumpAndSettle();
    expect(find.text('Message Send Failed'), findsNothing);

    showErrorDialog(context, 'Screenshare Unavailable',
        'Install FFmpeg to share your screen.');
    await tester.pumpAndSettle();
    expect(find.text('Screenshare Unavailable'), findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    expect(find.text('Screenshare Unavailable'), findsNothing);
    expect(find.text('Telepathy home'), findsOneWidget);
  });

  testWidgets('unsaved-changes confirmation reports which action was chosen',
      (WidgetTester tester) async {
    final context = await _pumpHome(tester);

    Future<bool> choose(Future<void> Function() action) async {
      final answer = unsavedConfirmation(context);
      await tester.pumpAndSettle();
      expect(find.text('Unsaved Changes'), findsOneWidget);
      await action();
      await tester.pumpAndSettle();
      expect(find.text('Unsaved Changes'), findsNothing);
      return answer;
    }

    expect(
        await choose(() => tester.tap(find.widgetWithText(TpButton, 'Leave'))),
        isTrue);
    expect(
        await choose(() => tester.tap(find.widgetWithText(TpButton, 'Cancel'))),
        isFalse);
    // Dismissing without choosing must keep the unsaved changes.
    expect(
        await choose(
            () => tester.sendKeyEvent(LogicalKeyboardKey.escape).then((_) {})),
        isFalse);
    expect(await choose(() => tester.tapAt(const Offset(4, 4))), isFalse);
  });

  testWidgets('update dialog closes with Later', (WidgetTester tester) async {
    final context = await _pumpHome(tester);

    final shown = showUpdateAvailableDialog(
      context,
      '0.9.4',
    );
    await tester.pumpAndSettle();
    expect(
        find.text('Telepathy 0.9.4 is available. '
            'Open the release page to download it.'),
        findsOneWidget);
    expect(find.widgetWithText(TpButton, 'View Release'), findsOneWidget);

    await tester.tap(find.widgetWithText(TpButton, 'Later'));
    await tester.pumpAndSettle();
    await shown;
    expect(find.text('Update Available'), findsNothing);
  });

  testWidgets('View Release opens the release page, whatever GitHub answers',
      (WidgetTester tester) async {
    final UrlLauncherPlatform realLauncher = UrlLauncherPlatform.instance;
    final _Browser browser = _Browser();
    UrlLauncherPlatform.instance = browser;
    addTearDown(() => UrlLauncherPlatform.instance = realLauncher);
    final context = await _pumpHome(tester);

    final UpdateCheckResult result = await UpdateChecker(
      client: MockClient((_) async => http.Response(
          '{"tag_name":"v2.11.0",'
          '"html_url":"https://telepathy-downloads.example/v2.11.0"}',
          200)),
      installedVersion: () async => '2.10.0',
    ).check();
    unawaited(showUpdateAvailableDialog(context, result.availableVersion!));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(TpButton, 'View Release'));
    await tester.pumpAndSettle();

    expect(browser.opened,
        ['https://github.com/chanderlud/telepathy/releases/latest']);
    expect(find.text('Update Available'), findsNothing);
  });

  testWidgets(
      'incoming-call prompt answers with its buttons and ignores Esc and the '
      'barrier', (WidgetTester tester) async {
    final context = await _pumpHome(tester);
    final caller =
        FakeContact(id: 'incoming-peer-ines', contactNickname: 'Inês Álvarez');

    final accepted =
        acceptCallPrompt(context, caller, Completer<void>().future);
    await tester.pumpAndSettle();
    expect(find.text('Accept call from Inês Álvarez?'), findsOneWidget);

    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.tapAt(const Offset(4, 4));
    await tester.pumpAndSettle();
    expect(find.text('Accept call from Inês Álvarez?'), findsOneWidget,
        reason: 'only an explicit answer or the timeout may close the prompt');

    await tester.tap(find.widgetWithText(TpButton, 'Accept'));
    await tester.pumpAndSettle();
    expect(await accepted, isTrue);
    expect(find.text('Accept call from Inês Álvarez?'), findsNothing);

    final denied = acceptCallPrompt(context, caller, Completer<void>().future);
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(TpButton, 'Deny'));
    await tester.pumpAndSettle();
    expect(await denied, isFalse);

    final ignored = acceptCallPrompt(context, caller, Completer<void>().future);
    await tester.pumpAndSettle();
    await tester.pump(const Duration(seconds: 10));
    await tester.pumpAndSettle();
    expect(await ignored, isFalse, reason: 'an unanswered prompt times out');
    expect(find.text('Accept call from Inês Álvarez?'), findsNothing);
  });

  testWidgets('a call from a contact with a very long name can be answered',
      (WidgetTester tester) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(360, 640);
    addTearDown(tester.view.reset);
    final BuildContext context = await _pumpHome(tester);

    final Future<bool> answer = acceptCallPrompt(
      context,
      FakeContact(id: 'long', contactNickname: 'Inês Álvarez ' * 60),
      Completer<void>().future,
    );
    await tester.pumpAndSettle();

    final Finder accept = find.widgetWithText(TpButton, 'Accept');
    expect(tester.getRect(accept).bottom, lessThan(640));
    await tester.tap(accept);
    await tester.pumpAndSettle();
    expect(await answer, isTrue);
  });

  testWidgets(
      'incoming-call prompt keeps the theme of the context that opened it',
      (WidgetTester tester) async {
    const Color teal = Color(0xFF14B8A6);
    final callerKey = GlobalKey();
    await pumpInShell(
      tester,
      TestPage(
        child: TelepathyTheme(
          data: TpThemeData.dark(accent: teal),
          child: SizedBox(key: callerKey),
        ),
      ),
    );

    final answer = acceptCallPrompt(
      callerKey.currentContext!,
      FakeContact(id: 'incoming-peer-theme', contactNickname: 'Mateo Silva'),
      Completer<void>().future,
    );
    await tester.pumpAndSettle();

    // The route lives on the root navigator, above the nested theme; only
    // the captured theme can give the button the caller's accent.
    expect(_buttonFill(tester, 'Accept'), teal);

    await tester.tap(find.widgetWithText(TpButton, 'Deny'));
    await tester.pumpAndSettle();
    expect(await answer, isFalse);
  });

  testWidgets(
      'backend cancellation cannot let an incoming-call timeout pop the original scaffold',
      (WidgetTester tester) async {
    final navigatorKey = GlobalKey<NavigatorState>();
    const homeKey = ValueKey<String>('incoming-call-race-home');
    final cancellation = Completer<void>();

    await pumpInShell(
      tester,
      const TestPage(key: homeKey, child: Text('Telepathy home')),
      navigatorKey: navigatorKey,
    );

    final prompt = acceptCallPrompt(
      navigatorKey.currentContext!,
      FakeContact(
        id: 'incoming-call-peer-57',
        contactNickname: 'Nora Garcia',
      ),
      cancellation.future,
    );
    await tester.pump();
    expect(find.text('Accept call from Nora Garcia?'), findsOneWidget);

    cancellation.complete();
    await tester.pump();
    expect(find.text('Accept call from Nora Garcia?'), findsNothing);

    await tester.pump(const Duration(seconds: 10));
    await tester.pumpAndSettle();

    expect(await prompt, isFalse);
    expect(find.byKey(homeKey), findsOneWidget,
        reason: 'the prompt timeout must not pop the original navigator route');
  });

  testWidgets(
      'backend cancellation removes the incoming prompt beneath a newer dialog',
      (WidgetTester tester) async {
    final navigatorKey = GlobalKey<NavigatorState>();
    const homeKey = ValueKey<String>('stacked-dialog-race-home');
    final cancellation = Completer<void>();

    await pumpInShell(
      tester,
      const TestPage(key: homeKey, child: Text('Telepathy home')),
      navigatorKey: navigatorKey,
    );

    final prompt = acceptCallPrompt(
      navigatorKey.currentContext!,
      FakeContact(
        id: 'incoming-call-peer-stacked-57',
        contactNickname: 'Mateo Silva',
      ),
      cancellation.future,
    );
    await tester.pump();

    // An update check finishing while the call prompt is open stacks a
    // newer dialog above it.
    final newerDialog = showUpdateAvailableDialog(
      navigatorKey.currentContext!,
      '0.9.4',
    );
    await tester.pumpAndSettle();
    expect(find.text('Accept call from Mateo Silva?'), findsOneWidget);
    expect(find.text('Update Available'), findsOneWidget);

    cancellation.complete();
    await tester.pumpAndSettle();

    expect(find.text('Accept call from Mateo Silva?'), findsNothing,
        reason: 'cancellation must remove the incoming prompt route itself');
    expect(find.text('Update Available'), findsOneWidget,
        reason: 'cancellation must not dismiss a newer dialog route');
    expect(await prompt, isFalse);

    await tester.tap(find.text('Later'));
    await tester.pumpAndSettle();
    await newerDialog;
    expect(find.byKey(homeKey), findsOneWidget);
  });

  testWidgets(
      'an incoming-call prompt that something else closed is a decline, and '
      'its timeout does nothing more', (WidgetTester tester) async {
    final context = await _pumpHome(tester);
    final caller =
        FakeContact(id: 'incoming-peer-ines', contactNickname: 'Inês Álvarez');

    final answer = acceptCallPrompt(context, caller, Completer<void>().future);
    await tester.pumpAndSettle();
    tester.state<NavigatorState>(find.byType(Navigator)).pop();
    await tester.pumpAndSettle();

    expect(await answer, isFalse);
    // Ten seconds on, the timeout would close a route that is already gone.
    await tester.pump(const Duration(seconds: 11));
    expect(tester.takeException(), isNull);
    expect(find.text('Telepathy home'), findsOneWidget);
  });

  testWidgets('an offer that ends after its answer leaves the answer alone',
      (WidgetTester tester) async {
    final context = await _pumpHome(tester);
    final caller =
        FakeContact(id: 'incoming-peer-ines', contactNickname: 'Inês Álvarez');
    final ended = Completer<void>();

    final answer = acceptCallPrompt(context, caller, ended.future);
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(TpButton, 'Accept'));
    await tester.pump();
    // The prompt is still fading out when the offer ends.
    ended.complete();
    await tester.pumpAndSettle();

    expect(await answer, isTrue);
    await tester.pump(const Duration(seconds: 11));
    expect(tester.takeException(), isNull);
  });

  testWidgets('a prompt asked for by a page that is gone is a decline',
      (WidgetTester tester) async {
    final context = await _pumpHome(tester);
    final caller =
        FakeContact(id: 'incoming-peer-ines', contactNickname: 'Inês Álvarez');
    await tester.pumpWidget(const SizedBox.shrink());

    expect(await acceptCallPrompt(context, caller, Completer<void>().future),
        isFalse);
  });

  testWidgets('a backend error is shown, unless the page that asked is gone',
      (WidgetTester tester) async {
    final context = await _pumpHome(tester);
    Future<void> refused() async =>
        throw const DartError(message: 'Łukasz cannot be reached');

    await reportBackendError(context, 'Session failed', refused);
    await tester.pumpAndSettle();
    expect(find.text('Session failed'), findsOneWidget);
    expect(find.text('Łukasz cannot be reached'), findsOneWidget);
    await tester.tap(find.widgetWithText(TpButton, 'Close'));
    await tester.pumpAndSettle();

    int calls = 0;
    await reportBackendError(context, 'Session failed', () async => calls++);
    await tester.pumpAndSettle();
    expect(calls, 1);
    expect(find.text('Session failed'), findsNothing,
        reason: 'a call that worked shows nothing');

    final answer = Completer<void>();
    final Future<void> late =
        reportBackendError(context, 'Session failed', () => answer.future);
    await tester.pumpWidget(const SizedBox.shrink());
    answer.completeError(const DartError(message: 'Łukasz cannot be reached'));
    await late;
    await tester.pumpAndSettle();
    expect(find.text('Session failed'), findsNothing);
    expect(tester.takeException(), isNull);
  });
}
