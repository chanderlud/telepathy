// The one place tests still depend on Material: production pages (HomePage,
// the settings route) sit on a Scaffold, which also gives Material widgets
// such as Slider and TextField the Material ancestor they assert. When
// TelepathyShell provides plain pages (plan PR 8), replace the Scaffold here
// with that page surface and drop the import.
// ignore: deprecated_member_use
import 'package:flutter/material.dart' show Scaffold;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/single_child_widget.dart';

import 'app_shell_harness.dart';

/// A page surface like the one production screens are mounted on.
class TestPage extends StatelessWidget {
  const TestPage({super.key, required this.child});

  final Widget child;

  @override
  Widget build(BuildContext context) => Scaffold(body: child);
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
