import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/profiles_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/sound_effects.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/widgets/contacts/contact_widget.dart';
import 'package:telepathy/widgets/contacts/contacts_list.dart';
import 'package:provider/single_child_widget.dart';

import '../../support/control_finders.dart';
import '../../support/fake_contact.dart';
import '../../support/scripted_backend.dart';
import '../../support/test_page.dart';

// The contact list and contact rows tell the user when the backend refuses a
// session start or manager restart, and follow the session manager's state.
// The tests recreate ux-1 and ux-3 from
// docs/findings/2026-12-18-network-race-audit/flutter-ux.md, and each failure
// message names its finding ID.
//
// The Rust bridge is faked at the `Telepathy` boundary only: the widgets and
// controllers under test are the production ones.
//
// ux-2 has no test here. It was fixed in core (phase 3 of
// docs/plans/2026-12-18-002-fix-network-race-audit-findings-plan.md): removing
// a contact retires only that contact, so deleting one during a call with
// someone else is safe. The core test
// `race_audit_facade_removing_bystander_contact_ends_active_call` and the
// system test `test_race_audit_removing_bystander_contact_keeps_active_call`
// guard it.

/// The backend's `ErrorKind::RuntimeNotReady` text, as `DartError.message`.
const String runtimeNotReady =
    'Runtime configuration has not been applied by the session manager';

/// The backend's `ErrorKind::ManagerRestartDuringCall` text.
const String restartDuringCall =
    'Cannot restart manager while a call is active';

void _markConnected(StateController controller, Contact contact) {
  controller.updateSession((
    contact.peerId(),
    const SessionStatus.connected(
      relayed: false,
      remoteAddress: '10.0.0.7:4160',
    ),
  ));
}

/// Runs [body] in a zone that collects the errors of futures nobody
/// listened to. The test binding fails a test outright on such an error, so
/// a test about whether the *user* was told must catch it here first.
Future<List<Object>> _collectUnhandled(Future<void> Function() body) async {
  final List<Object> escaped = <Object>[];
  await runZonedGuarded(body, (Object error, StackTrace stack) {
    escaped.add(error);
  });
  return escaped;
}

String _describeErrors(List<Object> escaped) => escaped
    .map((Object e) => e is DartError ? 'DartError(${e.message})' : '$e')
    .join(', ');

Future<void> _fillAddContactForm(
  WidgetTester tester, {
  required List<SingleChildWidget> providers,
  required String peerId,
}) async {
  await pumpPageInShell(
    tester,
    const Center(
      child: SizedBox(
        width: 600,
        height: 400,
        child: ContactsList(contacts: <Contact>[], rooms: <Room>[]),
      ),
    ),
    providers: providers,
    bundle: SvgAwareAssetBundle(emptyAsset),
  );

  await tester.tap(find.bySemanticsLabel('Add contact or room'));
  await tester.pumpAndSettle();
  await tester.tap(find.text('Contact'));
  await tester.pumpAndSettle();
  await tester.enterText(textFieldLabelled('Nickname'), 'Alice Ng');
  await tester.enterText(textFieldLabelled('Peer ID'), peerId);
  await tester.pump();
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() {
    FlutterSecureStorage.setMockInitialValues(<String, String>{});
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });

  tearDown(() {
    outgoingSoundHandle?.cancel();
    otherSoundHandle?.cancel();
    outgoingSoundHandle = null;
    otherSoundHandle = null;
    rootBundle.clear();
    SharedPreferencesAsyncPlatform.instance = null;
  });

  group('ux-1: start and restart errors are swallowed at the API surface', () {
    late RecordingSoundHandle handle;
    late RecordingSoundPlayer player;
    late ScriptedTelepathy telepathy;
    late StateController stateController;
    late ProfilesController profilesController;
    late FakeContact alice;

    setUp(() async {
      handle = RecordingSoundHandle();
      player = RecordingSoundPlayer(handle);
      telepathy = ScriptedTelepathy();
      stateController = StateController();
      profilesController = await seededProfilesController();
      alice = FakeContact(id: 'peer-alice', contactNickname: 'Alice Ng');
      stubRootBundle(emptyAsset);
    });

    testWidgets(
        'the retry-session button shows the backend error instead of '
        'dropping it', (WidgetTester tester) async {
      // An inactive session in a live iteration offers retry. The backend can
      // reject it if the iteration ends before the frontend gets that update.
      stateController.setSessionManager(ManagerState.active);
      stateController.updateSession((
        alice.peerId(),
        const SessionStatus.inactive(),
      ));
      telepathy.startSessionError = const DartError(message: runtimeNotReady);

      await pumpPageInShell(
        tester,
        ContactWidget(contact: alice),
        providers: backendProviders(
          state: stateController,
          profiles: profilesController,
          telepathy: telepathy,
          player: player,
        ),
        bundle: SvgAwareAssetBundle(emptyAsset),
      );

      final List<Object> escaped = await _collectUnhandled(() async {
        await tester.tap(
          buttonOf(find.bySemanticsLabel('Retry the session initiation')),
        );
        await pumpFrames(tester);
        await pumpFrames(tester);
      });

      expect(
        telepathy.startSessionCalls,
        1,
        reason: 'fixture precondition: the retry must reach the backend',
      );
      expect(
        find.textContaining(runtimeNotReady),
        findsOneWidget,
        reason: 'ux-1: a rejected startSession (RuntimeNotReady) must be '
            'shown to the user; the retry button left the row unchanged and '
            'the error escaped unhandled: ${_describeErrors(escaped)}',
      );
    });

    testWidgets(
      'the add-contact dialog shows a rejected startSession instead of '
      'closing silently',
      (WidgetTester tester) async {
        telepathy.startSessionError = const DartError(message: runtimeNotReady);

        await _fillAddContactForm(
          tester,
          providers: backendProviders(
            state: stateController,
            profiles: profilesController,
            telepathy: telepathy,
            player: player,
          ),
          peerId: 'peer-alice',
        );

        final List<Object> escaped = await _collectUnhandled(() async {
          await tester.tap(buttonOf(find.text('Add Contact')));
          await pumpFrames(tester);
          await pumpFrames(tester);
        });

        expect(
          telepathy.startSessionCalls,
          1,
          reason:
              'fixture precondition: adding the contact must start a session',
        );
        expect(
          find.textContaining(runtimeNotReady),
          findsOneWidget,
          reason: 'ux-1: a startSession rejected with RuntimeNotReady after '
              'adding a contact must be shown; the dialog closed and the new '
              'contact was left with no status and no retry: '
              '${_describeErrors(escaped)}',
        );
      },
    );

    testWidgets(
      'C23: add contact closes before reporting a rejected session start',
      (WidgetTester tester) async {
        const String peerId =
            'd51fd0c05f26fa8c107bd70ca8c530a20bf549350a4c214776e8cc941d194fba';
        await _fillAddContactForm(
          tester,
          providers: backendProviders(
            state: stateController,
            profiles: profilesController,
            telepathy: telepathy,
            player: player,
          ),
          peerId: peerId,
        );

        final escaped = await _collectUnhandled(() async {
          final response = Completer<void>();
          telepathy.startSessionResponse = response;
          telepathy.startSessionError = const DartError(
            message: runtimeNotReady,
          );
          await tester.tap(buttonOf(find.text('Add Contact')));
          await tester.pumpAndSettle();

          expect(telepathy.startSessionCalls, 1);
          expect(profilesController.getContact(peerId)?.nickname(), 'Alice Ng');
          expect(
            textFieldLabelled('Nickname'),
            findsNothing,
            reason: 'Adding the contact must close the form while the '
                'session start is still pending',
          );
          expect(find.textContaining(runtimeNotReady), findsNothing);

          response.complete();
          await tester.pumpAndSettle();
        });

        expect(
          find.textContaining(runtimeNotReady),
          findsOneWidget,
          reason: 'C23: a rejection after the add-contact form unmounts '
              'must be reported from the remaining screen. Escaped errors: '
              '${_describeErrors(escaped)}',
        );
        expect(escaped, isEmpty);
      },
    );

    testWidgets(
        'the restart-manager button shows the backend error instead of '
        'dropping it', (WidgetTester tester) async {
      stateController.setSessionManager(ManagerState.failed);
      telepathy.restartManagerError = const ManagerRestartError(
        refused: true,
        message: restartDuringCall,
      );

      await pumpPageInShell(
        tester,
        const Center(
          child: SizedBox(
            width: 600,
            height: 400,
            child: ContactsList(contacts: <Contact>[], rooms: <Room>[]),
          ),
        ),
        providers: backendProviders(
          state: stateController,
          profiles: profilesController,
          telepathy: telepathy,
          player: player,
        ),
        bundle: SvgAwareAssetBundle(emptyAsset),
      );

      final List<Object> escaped = await _collectUnhandled(() async {
        await tester.tap(
          buttonOf(find.bySemanticsLabel('Restart session manager')),
        );
        await pumpFrames(tester);
        await pumpFrames(tester);
      });

      expect(
        telepathy.restartManagerCalls,
        1,
        reason: 'fixture precondition: the restart must reach the backend',
      );
      expect(
        find.textContaining(restartDuringCall),
        findsOneWidget,
        reason: 'ux-1: a rejected restartManager (ManagerRestartDuringCall) '
            'must be shown; the header kept the failed icon and the error '
            'escaped unhandled: ${_describeErrors(escaped)}',
      );
    });
  });

  testWidgets(
    'ux-3: a manager restart retires the session statuses the rows show',
    (WidgetTester tester) async {
      final RecordingSoundHandle handle = RecordingSoundHandle();
      final RecordingSoundPlayer player = RecordingSoundPlayer(handle);
      final ScriptedTelepathy telepathy = ScriptedTelepathy();
      final StateController stateController = StateController();
      final ProfilesController profilesController =
          await seededProfilesController();
      stubRootBundle(emptyAsset);

      final FakeContact alice = FakeContact(
        id: 'peer-alice',
        contactNickname: 'Alice Ng',
      );
      _markConnected(stateController, alice);
      stateController.setSessionManager(ManagerState.active);

      await pumpPageInShell(
        tester,
        ContactWidget(contact: alice),
        providers: backendProviders(
          state: stateController,
          profiles: profilesController,
          telepathy: telepathy,
          player: player,
        ),
        bundle: SvgAwareAssetBundle(emptyAsset),
      );

      expect(
        find.bySemanticsLabel('Call icon'),
        findsOneWidget,
        reason: 'fixture precondition: a connected contact offers a call',
      );

      // The manager tears its iteration down (every session is drained; none
      // of them reports Inactive) and starts the next one.
      stateController.setSessionManager(ManagerState.stopped);
      await tester.pump();
      stateController.setSessionManager(ManagerState.starting);
      await tester.pump();

      expect(
        find.bySemanticsLabel('Call icon'),
        findsNothing,
        reason: 'ux-3: after Stopped/Starting no session exists, so the row '
            'must not keep showing Alice as connected with a call button; a '
            'call placed now waits for the new runtime and then fails',
      );
      expect(
        find.bySemanticsLabel('Offline icon'),
        findsOneWidget,
        reason: 'ux-3: a contact without a live session shows as offline',
      );
    },
  );
}
