import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/interface_controller.dart';
import 'package:telepathy/ui/ui.dart';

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
}
