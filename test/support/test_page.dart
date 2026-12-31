import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/single_child_widget.dart';
import 'package:telepathy/ui/ui.dart';

import 'app_shell_harness.dart';

/// A page surface like the one production screens are mounted on: the app
/// background under the shell's default text style.
class TestPage extends StatelessWidget {
  const TestPage({super.key, required this.child});

  final Widget child;

  @override
  Widget build(BuildContext context) =>
      ColoredBox(color: context.tp.colors.bgApp, child: child);
}

/// [buildInShell] with [child] mounted on a [TestPage].
Widget buildPageInShell(
  Widget child, {
  List<SingleChildWidget> providers = const <SingleChildWidget>[],
  AssetBundle? bundle,
  GlobalKey<NavigatorState>? navigatorKey,
}) {
  return buildInShell(
    TestPage(child: child),
    providers: providers,
    bundle: bundle,
    navigatorKey: navigatorKey,
  );
}

/// [pumpInShell] with [child] mounted on a [TestPage].
Future<void> pumpPageInShell(
  WidgetTester tester,
  Widget child, {
  List<SingleChildWidget> providers = const <SingleChildWidget>[],
  Size? size,
  AssetBundle? bundle,
  GlobalKey<NavigatorState>? navigatorKey,
}) {
  return pumpInShell(
    tester,
    TestPage(child: child),
    providers: providers,
    size: size,
    bundle: bundle,
    navigatorKey: navigatorKey,
  );
}

/// Pumps a plain home page and returns a context on the app's navigator.
Future<BuildContext> pumpHomeContext(WidgetTester tester) async {
  final navigatorKey = GlobalKey<NavigatorState>();
  await pumpInShell(
    tester,
    const TestPage(child: Text('Telepathy home')),
    navigatorKey: navigatorKey,
  );
  return navigatorKey.currentContext!;
}
