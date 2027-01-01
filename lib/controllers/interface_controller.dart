import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/controllers/turn_queue.dart';

class InterfaceController with ChangeNotifier {
  final SharedPreferencesAsync options;

  InterfaceController({required this.options});

  late int primaryColor;

  Future<void> init() async {
    primaryColor = await options.getInt('primaryColor') ?? 0xFF5538e5;
    notifyListeners();
  }

  final TurnQueue _writes = TurnQueue();

  /// Completes once every change made so far was written.
  Future<void> settled() => _writes.settled;

  /// Hands every change that waits for its turn to the store at once.
  void saveNow() => _writes.startWaiting();

  /// The color is in use at once. Writes take turns, because a store may
  /// finish two of them in either order, and one that fails is only logged.
  Future<void> setPrimaryColor(int color) {
    primaryColor = color;
    notifyListeners();
    return _writes.add(() async {
      try {
        await options.setInt('primaryColor', color);
      } catch (error) {
        DebugConsole.error('Failed to save the primary color: $error');
      }
    }, mayStartEarly: true);
  }
}
