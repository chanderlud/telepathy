import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/interface_controller.dart';
import 'package:telepathy/ui/ui.dart';

import '../../support/app_shell_harness.dart';

/// Accents a user might pick in General settings, including the extremes the
/// hex field accepts.
const List<({String name, Color accent, Color hover})> _accents = [
  (
    name: 'default violet',
    accent: Color(0xFF5538E5),
    // 0x55 * 0.9 = 76.5 -> 0x4C, 0x38 * 0.9 = 50.4 -> 0x32,
    // 0xE5 * 0.9 = 206.1 -> 0xCE
    hover: Color(0xFF4C32CE),
  ),
  (name: 'teal', accent: Color(0xFF14B8A6), hover: Color(0xFF12A595)),
  (name: 'pure white', accent: Color(0xFFFFFFFF), hover: Color(0xFFE5E5E5)),
  (name: 'pure black', accent: Color(0xFF000000), hover: Color(0xFF000000)),
  (
    name: 'half-transparent violet keeps its alpha',
    accent: Color(0x805538E5),
    hover: Color(0x804C32CE),
  ),
];

void main() {
  group('TpThemeData accent derivation', () {
    for (final accentCase in _accents) {
      test('derives accentHover for ${accentCase.name}', () {
        final TpColors colors =
            TpThemeData.dark(accent: accentCase.accent).colors;

        expect(colors.accent, accentCase.accent);
        expect(colors.accentHover, accentCase.hover);
      });
    }

    test('an explicit accentHover wins over the derived shade', () {
      final TpColors colors = TpThemeData.dark(
        accent: const Color(0xFF5538E5),
        accentHover: const Color(0xFFE11D48),
      ).colors;

      expect(colors.accent, const Color(0xFF5538E5));
      expect(colors.accentHover, const Color(0xFFE11D48));
    });

    test('the default theme uses the default accent', () {
      expect(TpThemeData.dark().colors.accent, TpColors.defaultAccent);
      expect(TpColors.defaultAccent, const Color(0xFF5538E5));
    });

    test('accentHover matches InterfaceController.secondaryColor', () async {
      SharedPreferencesAsyncPlatform.instance =
          InMemorySharedPreferencesAsync.empty();
      addTearDown(() => SharedPreferencesAsyncPlatform.instance = null);
      final controller = InterfaceController(options: SharedPreferencesAsync());
      await controller.init();

      for (final accentCase in _accents) {
        await controller.setPrimaryColor(accentCase.accent.toARGB32());

        final TpColors colors =
            TpThemeData.dark(accent: Color(controller.primaryColor)).colors;
        expect(
          colors.accentHover,
          Color(controller.secondaryColor),
          reason: accentCase.name,
        );
      }
    });
  });

  group('TpThemeData.lerp', () {
    final TpThemeData violet =
        TpThemeData.dark(accent: const Color(0xFF5538E5));
    final TpThemeData teal = TpThemeData.dark(accent: const Color(0xFF14B8A6));

    test('returns the endpoints at 0 and 1', () {
      expect(TpThemeData.lerp(violet, teal, 0), violet);
      expect(TpThemeData.lerp(violet, teal, 1), teal);
    });

    test('blends the accent pair and keeps the fixed palette', () {
      final TpColors mid = TpThemeData.lerp(violet, teal, 0.5).colors;

      expect(mid.accent,
          Color.lerp(violet.colors.accent, teal.colors.accent, 0.5));
      expect(
        mid.accentHover,
        Color.lerp(violet.colors.accentHover, teal.colors.accentHover, 0.5),
      );
      expect(mid.bgPanel, const Color(0xFF191919));
      expect(mid.bgRaised, const Color(0xFF27292A));
      expect(mid.dangerText, const Color(0xFFCF6679));
    });

    test('equality follows the accent pair', () {
      expect(TpThemeData.dark(accent: const Color(0xFF5538E5)), violet);
      expect(
        TpThemeData.dark(accent: const Color(0xFF5538E5)).hashCode,
        violet.hashCode,
      );
      expect(teal == violet, isFalse);
    });
  });

  group('TelepathyTheme', () {
    testWidgets('falls back to the default theme when none is installed',
        (WidgetTester tester) async {
      late TpThemeData seen;
      await tester.pumpWidget(Builder(builder: (BuildContext context) {
        seen = context.tp;
        return const SizedBox();
      }));

      expect(seen, TpThemeData.dark());
    });

    testWidgets('rebuilds dependents only when the theme changes',
        (WidgetTester tester) async {
      int builds = 0;
      final Widget probe = Builder(builder: (BuildContext context) {
        builds++;
        context.tp;
        return const SizedBox();
      });

      Widget themed(Color accent) => TelepathyTheme(
            data: TpThemeData.dark(accent: accent),
            child: probe,
          );

      await tester.pumpWidget(themed(const Color(0xFF5538E5)));
      expect(builds, 1);

      await tester.pumpWidget(themed(const Color(0xFF5538E5)));
      expect(builds, 1, reason: 'an equal theme must not notify');

      await tester.pumpWidget(themed(const Color(0xFF14B8A6)));
      expect(builds, 2);
    });

    testWidgets('InheritedTheme.capture carries the theme into a root route',
        (WidgetTester tester) async {
      const Color shellAccent = Color(0xFF5538E5);
      const Color localAccent = Color(0xFFE11D48);
      late BuildContext localContext;

      await pumpInShell(
        tester,
        TelepathyTheme(
          data: TpThemeData.dark(accent: localAccent),
          child: Builder(builder: (BuildContext context) {
            localContext = context;
            return const SizedBox();
          }),
        ),
        accent: shellAccent,
      );

      Future<TpThemeData> openRoute({required bool capture}) async {
        final NavigatorState navigator =
            Navigator.of(localContext, rootNavigator: true);
        final CapturedThemes themes = InheritedTheme.capture(
          from: localContext,
          to: navigator.context,
        );
        late TpThemeData seen;
        final Widget page = Builder(builder: (BuildContext context) {
          seen = context.tp;
          return const SizedBox();
        });
        navigator.push(PageRouteBuilder<void>(
          pageBuilder: (_, __, ___) => capture ? themes.wrap(page) : page,
        ));
        await tester.pumpAndSettle();
        navigator.pop();
        await tester.pumpAndSettle();
        return seen;
      }

      expect((await openRoute(capture: true)).colors.accent, localAccent);
      expect(
        (await openRoute(capture: false)).colors.accent,
        shellAccent,
        reason: 'without capture the route only sees the shell theme',
      );
    });

    testWidgets('the shell animates accent changes over 200 ms',
        (WidgetTester tester) async {
      const Color from = Color(0xFF5538E5);
      const Color to = Color(0xFF14B8A6);
      late TpColors seen;
      final Widget probe = Builder(builder: (BuildContext context) {
        seen = context.tp.colors;
        return const SizedBox();
      });

      await tester.pumpWidget(buildInShell(probe, accent: from));
      expect(seen.accent, from);

      await tester.pumpWidget(buildInShell(probe, accent: to));
      await tester.pump(const Duration(milliseconds: 100));
      expect(seen.accent, Color.lerp(from, to, 0.5));
      expect(
        seen.accentHover,
        Color.lerp(
          TpThemeData.dark(accent: from).colors.accentHover,
          TpThemeData.dark(accent: to).colors.accentHover,
          0.5,
        ),
      );

      await tester.pump(const Duration(milliseconds: 100));
      expect(seen, TpThemeData.dark(accent: to).colors);
    });
  });
}
