import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/interface_controller.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/ui/ui.dart';

import '../support/preferences/parked_preferences.dart';

void main() {
  setUp(() {
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });
  tearDown(() => SharedPreferencesAsyncPlatform.instance = null);

  test('the accent starts as the default and tells its listeners', () async {
    final InterfaceController controller =
        InterfaceController(options: SharedPreferencesAsync());
    int notifications = 0;
    controller.addListener(() => notifications++);

    await controller.init();

    expect(controller.primaryColor, TpColors.defaultAccent.toARGB32());
    expect(notifications, 1);
  });

  test('a chosen accent is announced, stored and there after a restart',
      () async {
    final InterfaceController controller =
        InterfaceController(options: SharedPreferencesAsync());
    await controller.init();
    int notifications = 0;
    controller.addListener(() => notifications++);

    await controller.setPrimaryColor(0xFF1E88E5);

    expect(controller.primaryColor, 0xFF1E88E5);
    expect(notifications, 1);
    expect(await SharedPreferencesAsync().getInt('primaryColor'), 0xFF1E88E5);

    final InterfaceController restarted =
        InterfaceController(options: SharedPreferencesAsync());
    await restarted.init();
    expect(restarted.primaryColor, 0xFF1E88E5);
  });

  test('an accent is in use before it is saved, and saves take turns',
      () async {
    final ParkedPreferences store = ParkedPreferences();
    SharedPreferencesAsyncPlatform.instance = store;
    final InterfaceController controller =
        InterfaceController(options: SharedPreferencesAsync());
    await controller.init();
    int notifications = 0;
    controller.addListener(() => notifications++);
    store.parking = true;

    final Future<void> first = controller.setPrimaryColor(0xFF1E88E5);
    final Future<void> second = controller.setPrimaryColor(0xFFFF8800);
    await pumpEventQueue();
    expect(controller.primaryColor, 0xFFFF8800);
    expect(notifications, 2, reason: 'the accent does not wait for the disk');
    expect(store.waiting, <String>['primaryColor']);

    store.finish('primaryColor');
    await pumpEventQueue();
    store.finish('primaryColor');
    await Future.wait(<Future<void>>[first, second]);
    expect(await SharedPreferencesAsync().getInt('primaryColor'), 0xFFFF8800);
  });

  test('an accent that cannot be saved is still in use, and the failure logged',
      () async {
    final _FullDisk store = _FullDisk();
    SharedPreferencesAsyncPlatform.instance = store;
    final InterfaceController controller =
        InterfaceController(options: SharedPreferencesAsync());
    await controller.init();
    console.logs.clear();

    await controller.setPrimaryColor(0xFF1E88E5);

    expect(controller.primaryColor, 0xFF1E88E5);
    expect(
        console.logs.where((Log log) =>
            log.type == 'error' && log.message.contains('no-space')),
        hasLength(1));
  });
}

final class _FullDisk extends InMemorySharedPreferencesAsync {
  _FullDisk() : super.empty();

  @override
  Future<bool> setInt(
          String key, int value, SharedPreferencesOptions options) =>
      throw PlatformException(code: 'no-space');
}
