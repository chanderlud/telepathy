import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/ui.dart';

/// A Material-free app root for component tests: WidgetsApp with the
/// Telepathy theme and default text style. Using WidgetsApp proves the
/// components need no Material ancestor.
Widget tpTestApp({required Widget home, TpThemeData? theme}) {
  final TpThemeData data = theme ?? TpThemeData.dark();
  return WidgetsApp(
    color: data.colors.accent,
    debugShowCheckedModeBanner: false,
    textStyle: data.type.base,
    pageRouteBuilder: <T>(RouteSettings settings, WidgetBuilder builder) {
      return PageRouteBuilder<T>(
        settings: settings,
        pageBuilder: (BuildContext context, Animation<double> animation,
                Animation<double> secondaryAnimation) =>
            builder(context),
      );
    },
    builder: (BuildContext context, Widget? child) =>
        TelepathyTheme(data: data, child: child!),
    home: ColoredBox(color: data.colors.bgApp, child: home),
  );
}

/// Loads the bundled Nunito faces so golden text matches production.
Future<void> loadNunito() async {
  final FontLoader loader = FontLoader('Nunito');
  for (final String name in const <String>[
    'Nunito-Regular.ttf',
    'Nunito-Medium.ttf',
    'Nunito-SemiBold.ttf',
    'Nunito-Bold.ttf',
  ]) {
    final Uint8List bytes =
        await File('assets/fonts/nunito/$name').readAsBytes();
    loader.addFont(Future<ByteData>.value(bytes.buffer.asByteData()));
  }
  await loader.load();
}
