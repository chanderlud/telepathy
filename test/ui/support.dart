import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/components/tp_toast.dart';
import 'package:telepathy/ui/ui.dart';

/// A Material-free app root for component tests: WidgetsApp with the
/// Telepathy theme and default text style, plus an optional toast host.
///
/// Using WidgetsApp proves the components work without any Material
/// ancestor, which is the state the app ends up in.
Widget tpTestApp({
  required Widget home,
  GlobalKey<NavigatorState>? navigatorKey,
  TpThemeData? theme,
  bool toastHost = false,
}) {
  final TpThemeData data = theme ?? TpThemeData.dark();
  return WidgetsApp(
    color: data.colors.accent,
    debugShowCheckedModeBanner: false,
    navigatorKey: navigatorKey,
    textStyle: data.type.base,
    pageRouteBuilder: <T>(RouteSettings settings, WidgetBuilder builder) {
      return PageRouteBuilder<T>(
        settings: settings,
        pageBuilder: (BuildContext context, Animation<double> animation,
                Animation<double> secondaryAnimation) =>
            builder(context),
      );
    },
    builder: (BuildContext context, Widget? child) {
      Widget app = child!;
      if (toastHost) app = TpToastHost(child: app);
      return TelepathyTheme(data: data, child: app);
    },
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
