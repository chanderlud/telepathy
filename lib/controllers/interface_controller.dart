import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';

class InterfaceController with ChangeNotifier {
  final SharedPreferencesAsync options;

  InterfaceController({required this.options});

  late int primaryColor;

  Future<void> init() async {
    primaryColor = await options.getInt('primaryColor') ?? 0xFF5538e5;
    notifyListeners();
  }

  Future<void> setPrimaryColor(int color) async {
    primaryColor = color;
    await options.setInt('primaryColor', color);
    notifyListeners();
  }
}
