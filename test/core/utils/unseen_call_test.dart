import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/console.dart';
import 'package:telepathy/core/utils/unseen_call.dart';

import '../../support/fake_contact.dart';

class _EndedCalls extends Fake implements Telepathy {
  final List<int?> ended = <int?>[];

  @override
  Future<void> endCall({int? callId}) async => ended.add(callId);
}

void main() {
  late StateController stateController;
  late _EndedCalls telepathy;

  Future<bool> receive(CallState state) => isForUnseenCall(7, state,
      stateController: stateController, telepathy: telepathy);

  setUp(() {
    stateController = StateController();
    addTearDown(stateController.dispose);
    telepathy = _EndedCalls();
    final int logCount = console.logs.length;
    addTearDown(() => console.logs.removeRange(logCount, console.logs.length));
  });

  test('a call that connects while none is shown is ended', () async {
    expect(await receive(const CallState.connected()), isTrue);
    expect(telepathy.ended, [7]);
  });

  test('other late call states are only ignored', () async {
    expect(await receive(const CallState.callEnded('', true)), isTrue);
    expect(await receive(const CallState.waiting()), isTrue);
    expect(telepathy.ended, isEmpty);
  });

  test('a call the app shows is left alone', () async {
    stateController.setStatus('Connecting');
    stateController.setPendingContact(
        FakeContact(id: 'ada-lovelace', contactNickname: 'Ada Lovelace'));

    expect(await receive(const CallState.connected()), isFalse);
    expect(telepathy.ended, isEmpty);
  });

  test('a late Connected of another call ends that call, not the one shown',
      () async {
    stateController.setAcceptedCall(
        FakeContact(id: 'ada-lovelace', contactNickname: 'Ada Lovelace'), 8);

    expect(await receive(const CallState.connected()), isTrue);
    expect(telepathy.ended, [7]);
    expect(stateController.callLifecycle, CallLifecycle.connecting);
  });
}
