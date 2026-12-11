import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:provider/single_child_widget.dart';
import 'package:telepathy/ui/shell/telepathy_shell.dart';

/// Wraps [child] in the production app shell (theme, navigator, text
/// defaults) and the given [providers].
Widget buildInShell(
  Widget child, {
  List<SingleChildWidget> providers = const <SingleChildWidget>[],
  AssetBundle? bundle,
  GlobalKey<NavigatorState>? navigatorKey,
  Color? accent,
}) {
  Widget app = accent == null
      ? TelepathyShell(navigatorKey: navigatorKey, home: child)
      : TelepathyShell(navigatorKey: navigatorKey, accent: accent, home: child);
  if (providers.isNotEmpty) {
    app = MultiProvider(providers: providers, child: app);
  }
  if (bundle != null) {
    app = DefaultAssetBundle(bundle: bundle, child: app);
  }
  return app;
}

/// Pumps [child] inside the production app shell. When [size] is given the
/// test view is resized to it at a device pixel ratio of 1.
Future<void> pumpInShell(
  WidgetTester tester,
  Widget child, {
  List<SingleChildWidget> providers = const <SingleChildWidget>[],
  Size? size,
  AssetBundle? bundle,
  GlobalKey<NavigatorState>? navigatorKey,
  Color? accent,
}) async {
  if (size != null) {
    tester.view.devicePixelRatio = 1.0;
    tester.view.physicalSize = size;
    addTearDown(tester.view.reset);
  }
  await tester.pumpWidget(buildInShell(
    child,
    providers: providers,
    bundle: bundle,
    navigatorKey: navigatorKey,
    accent: accent,
  ));
}
