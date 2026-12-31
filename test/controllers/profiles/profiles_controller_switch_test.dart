import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/core/rust/frb_generated.dart';

import '../../support/native_rust_lib.dart';
import 'support/failing_stores.dart';
import 'support/profiles_fixture.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  // Profile creation generates real identity keys through the Rust core.
  setUpAll(initNativeRustLib);

  tearDownAll(RustLib.dispose);

  setUp(() {
    FlutterSecureStorage.setMockInitialValues(<String, String>{});
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });

  tearDown(() {
    SharedPreferencesAsyncPlatform.instance = null;
  });

  test('prepare rejection leaves active profile unchanged', () async {
    final fixture = await profilesFixture();
    fixture.telepathy.prepareError = StateError('invalid target');

    await expectLater(
      fixture.controller
          .switchActiveProfile('beta', telepathy: fixture.telepathy),
      throwsStateError,
    );

    expect(fixture.controller.activeProfile, 'alpha');
    expect(fixture.controller.isIdentitySwitchPending, isFalse);
    expect(await fixture.options.getString('activeProfile'), 'alpha');
    expect(fixture.telepathy.commits, 0);
  });

  test('persistence failure disposes prepared token and keeps active profile',
      () async {
    final fixture = await profilesFixture(options: ThrowingPreferences());
    (fixture.options as ThrowingPreferences).failures.failActiveWrite = true;

    await expectLater(
      fixture.controller
          .switchActiveProfile('beta', telepathy: fixture.telepathy),
      throwsA(isA<Object>()),
    );

    expect(fixture.controller.activeProfile, 'alpha');
    expect(await fixture.options.getString('activeProfile'), 'alpha');
    expect(fixture.telepathy.disposals, 1);
    expect(fixture.telepathy.commits, 0);
  });

  test('confirmed persistence selects memory target before synchronous commit',
      () async {
    final fixture = await profilesFixture();
    fixture.telepathy.onCommit = () {
      expect(fixture.controller.activeProfile, 'beta');
    };

    await fixture.controller
        .switchActiveProfile('beta', telepathy: fixture.telepathy);

    expect(await fixture.options.getString('activeProfile'), 'beta');
    expect(fixture.controller.activeProfile, 'beta');
    expect(fixture.telepathy.commits, 1);
  });

  test('switch remains pending until runtime-ready commit completes', () async {
    final fixture = await profilesFixture();
    fixture.telepathy.pauseCommit();
    var completed = false;
    final switching = fixture.controller
        .switchActiveProfile('beta', telepathy: fixture.telepathy)
        .then((_) => completed = true);

    await fixture.telepathy.commitEntered.future;

    expect(fixture.controller.isIdentitySwitchPending, isTrue);
    expect(completed, isFalse);

    fixture.telepathy.releaseCommit();
    await switching;

    expect(fixture.controller.isIdentitySwitchPending, isFalse);
    expect(fixture.controller.activeProfile, 'beta');
    expect(await fixture.options.getString('activeProfile'), 'beta');
  });

  test('terminal commit failure keeps durable target and clears pending',
      () async {
    final fixture = await profilesFixture();
    fixture.telepathy.pauseCommit();
    final switching = fixture.controller
        .switchActiveProfile('beta', telepathy: fixture.telepathy);

    await fixture.telepathy.commitEntered.future;
    fixture.telepathy.commitError = StateError('runtime not ready');
    fixture.telepathy.releaseCommit();

    await expectLater(switching, throwsStateError);

    expect(fixture.controller.isIdentitySwitchPending, isFalse);
    expect(fixture.controller.activeProfile, 'beta');
    expect(await fixture.options.getString('activeProfile'), 'beta');
  });

  test('queued switches converge on latest target', () async {
    final fixture = await profilesFixture();
    fixture.telepathy.pausePrepare();
    final first = fixture.controller
        .switchActiveProfile('beta', telepathy: fixture.telepathy);
    final second = fixture.controller
        .switchActiveProfile('gamma', telepathy: fixture.telepathy);
    await fixture.telepathy.prepareEntered.future;
    fixture.telepathy.releasePrepare();
    await Future.wait(<Future<void>>[first, second]);

    expect(fixture.controller.activeProfile, 'gamma');
    expect(fixture.telepathy.commits, 2);
  });

  test('a save that ends after the controller is gone announces nothing',
      () async {
    final fixture = await profilesFixture();
    final Future<void> saved = fixture.controller
        .switchActiveProfile('beta', telepathy: fixture.telepathy);
    fixture.controller.dispose();

    await saved;

    expect(await fixture.options.getString('activeProfile'), 'beta');
  });

  test('the active profile stays when it is not the first of the list',
      () async {
    final fixture = await profilesFixture();
    await fixture.controller
        .switchActiveProfile('beta', telepathy: fixture.telepathy);

    await fixture.controller
        .removeProfile('gamma', telepathy: fixture.telepathy);

    expect(fixture.controller.activeProfile, 'beta');
    expect(await fixture.options.getString('activeProfile'), 'beta');
    expect(fixture.telepathy.commits, 1);
  });

  test('a switch is announced when it starts and when it is over', () async {
    final fixture = await profilesFixture();
    final List<(String, bool)> announced = <(String, bool)>[];
    fixture.controller.addListener(() => announced.add((
          fixture.controller.activeProfile,
          fixture.controller.isIdentitySwitchPending,
        )));

    await fixture.controller
        .switchActiveProfile('beta', telepathy: fixture.telepathy);

    expect(announced, <(String, bool)>[('alpha', true), ('beta', false)]);
  });
}
