import 'package:flutter/gestures.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../support/app_shell_harness.dart';
import '../../widgets/home/support/layout_harness.dart';

const Size _screen = Size(400, 600);
const Widget _home = Center(child: Text('Conversations'));
const Widget _settings = Center(child: Text('Audio settings'));
final TargetPlatformVariant _ios =
    TargetPlatformVariant.only(TargetPlatform.iOS);

Future<TpPageRoute<void>> _openSettings(
  WidgetTester tester, {
  Widget child = _settings,
  TextDirection direction = TextDirection.ltr,
}) async {
  final GlobalKey<NavigatorState> key = GlobalKey<NavigatorState>();
  await pumpInShell(
      tester,
      Directionality(
        textDirection: direction,
        child: Navigator(
          key: key,
          onGenerateRoute: (_) => TpPageRoute<void>(builder: (_) => _home),
        ),
      ),
      size: _screen);
  final TpPageRoute<void> route = TpPageRoute<void>(builder: (_) => child);
  key.currentState!.push(route);
  await tester.pumpAndSettle();
  return route;
}

Future<TestGesture> _slowDrag(
  WidgetTester tester, {
  double startX = 8,
  double distance = 220,
}) async {
  final TestGesture drag = await tester.startGesture(Offset(startX, 200));
  for (int step = 1; step <= 4; step++) {
    await drag.moveBy(Offset(distance / 4, 0),
        timeStamp: Duration(milliseconds: step * 150));
    await tester.pump(const Duration(milliseconds: 150));
  }
  return drag;
}

Future<void> _release(WidgetTester tester, TestGesture drag) async {
  await drag.up(timeStamp: const Duration(milliseconds: 800));
  await tester.pumpAndSettle();
}

void main() {
  setUpAll(Harness.loadAppFont);

  testWidgets('an iOS edge drag fades Settings and pops past halfway',
      (tester) async {
    final TpPageRoute<void> route = await _openSettings(tester);
    final NavigatorState nav = route.navigator!;
    final TestGesture drag = await _slowDrag(tester);
    expect(route.animation!.value, closeTo(1 - 220 / _screen.width, 0.01));
    expect(nav.userGestureInProgress, isTrue);
    final FadeTransition fade = tester.widget(find
        .ancestor(
            of: find.text('Audio settings'),
            matching: find.byType(FadeTransition))
        .first);
    expect(fade.opacity.value, inExclusiveRange(0.0, 1.0));

    await _release(tester, drag);
    expect(find.text('Audio settings'), findsNothing);
    expect(find.text('Conversations'), findsOneWidget);
    expect(nav.userGestureInProgress, isFalse);
  }, variant: _ios);

  testWidgets('a drag starting 60 px from the edge stays with the page',
      (tester) async {
    double pageDrag = 0;
    final TpPageRoute<void> route = await _openSettings(tester,
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onHorizontalDragUpdate: (details) =>
              pageDrag += details.primaryDelta!,
          child: _settings,
        ));
    final TestGesture drag = await _slowDrag(tester, startX: 60);
    expect(pageDrag, greaterThan(0));
    expect(route.animation!.value, 1);
    expect(route.navigator!.userGestureInProgress, isFalse);
    await _release(tester, drag);
    expect(route.isCurrent, isTrue);
  }, variant: _ios);

  testWidgets('a short slow edge drag snaps back', (tester) async {
    final TpPageRoute<void> route = await _openSettings(tester);
    final TestGesture drag = await _slowDrag(tester, distance: 96);
    expect(route.animation!.value, inExclusiveRange(0.5, 1.0));
    await _release(tester, drag);
    expect(route.isCurrent, isTrue);
    expect(route.animation!.value, 1);
    expect(route.navigator!.userGestureInProgress, isFalse);
  }, variant: _ios);

  testWidgets('a short edge drag that is let go in motion snaps back too',
      (tester) async {
    final TpPageRoute<void> route = await _openSettings(tester);
    final TestGesture drag = await tester.startGesture(const Offset(8, 200));
    // Half the width of the page per second, which is no fling.
    for (int step = 1; step <= 24; step++) {
      await drag.moveBy(const Offset(4, 0),
          timeStamp: Duration(milliseconds: step * 20));
      await tester.pump(const Duration(milliseconds: 20));
    }
    await drag.up(timeStamp: const Duration(milliseconds: 481));
    await tester.pumpAndSettle();
    expect(route.isCurrent, isTrue);
  }, variant: _ios);

  testWidgets('a short back fling from the RTL edge pops Settings',
      (tester) async {
    final TpPageRoute<void> route =
        await _openSettings(tester, direction: TextDirection.rtl);
    final TestGesture wrongEdge = await _slowDrag(tester);
    expect(route.animation!.value, 1);
    await _release(tester, wrongEdge);
    await tester.flingFrom(const Offset(392, 200), const Offset(-100, 0), 1600);
    await tester.pumpAndSettle();
    expect(find.text('Audio settings'), findsNothing);
    expect(find.text('Conversations'), findsOneWidget);
  }, variant: _ios);

  testWidgets('Android and Linux deliver edge drags to page content',
      (tester) async {
    double pageDrag = 0;
    final TpPageRoute<void> route = await _openSettings(tester,
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onHorizontalDragUpdate: (details) =>
              pageDrag += details.primaryDelta!,
          child: _settings,
        ));
    final TestGesture drag = await _slowDrag(tester);
    expect(pageDrag, greaterThan(0));
    expect(route.animation!.value, 1);
    expect(route.navigator!.userGestureInProgress, isFalse);
    await _release(tester, drag);
    expect(route.isCurrent, isTrue);
  },
      variant: const TargetPlatformVariant(
          <TargetPlatform>{TargetPlatform.android, TargetPlatform.linux}));

  testWidgets('a PopScope can prevent an edge gesture from starting',
      (tester) async {
    final TpPageRoute<void> route = await _openSettings(tester,
        child: const PopScope<void>(canPop: false, child: _settings));
    final TestGesture drag = await _slowDrag(tester);
    expect(route.animation!.value, 1);
    expect(route.navigator!.userGestureInProgress, isFalse);
    await _release(tester, drag);
    expect(route.isCurrent, isTrue);
  }, variant: _ios);

  testWidgets('a PopScope veto during a swipe restores Settings',
      (tester) async {
    final ValueNotifier<bool> canPop = ValueNotifier<bool>(true);
    addTearDown(canPop.dispose);
    final List<bool> attempts = <bool>[];
    final TpPageRoute<void> route = await _openSettings(
      tester,
      child: ValueListenableBuilder<bool>(
        valueListenable: canPop,
        builder: (_, allowed, child) => PopScope<void>(
          canPop: allowed,
          onPopInvokedWithResult: (didPop, _) => attempts.add(didPop),
          child: child!,
        ),
        child: _settings,
      ),
    );
    final TestGesture drag = await _slowDrag(tester);
    expect(route.animation!.value, lessThan(0.5));
    canPop.value = false;
    await tester.pump();
    await _release(tester, drag);
    expect(attempts, <bool>[false]);
    expect(route.isCurrent, isTrue);
    expect(route.animation!.value, 1);
    expect(route.navigator!.userGestureInProgress, isFalse);
  }, variant: _ios);

  testWidgets('the first route ignores the edge drag', (tester) async {
    await pumpInShell(tester, _home, size: _screen);
    final ModalRoute<void> route =
        ModalRoute.of<void>(tester.element(find.text('Conversations')))!;
    final TestGesture drag = await _slowDrag(tester);
    expect(route.animation!.value, 1);
    expect(route.navigator!.userGestureInProgress, isFalse);
    await _release(tester, drag);
    expect(route.isCurrent, isTrue);
  }, variant: _ios);

  testWidgets('another navigator gesture takes precedence', (tester) async {
    final TpPageRoute<void> route = await _openSettings(tester);
    final NavigatorState nav = route.navigator!;
    nav.didStartUserGesture();
    await tester.pump();
    final TestGesture drag = await _slowDrag(tester);
    expect(route.animation!.value, 1);
    await _release(tester, drag);
    expect(route.isCurrent, isTrue);
    expect(nav.userGestureInProgress, isTrue);
    nav.didStopUserGesture();
    expect(nav.userGestureInProgress, isFalse);
  }, variant: _ios);

  testWidgets('only cancelling the active touch cancels the swipe',
      (tester) async {
    final TpPageRoute<void> route = await _openSettings(tester);
    final TestGesture drag = await _slowDrag(tester);
    final double progress = route.animation!.value;
    final TestGesture other = await tester.startGesture(const Offset(8, 320));
    await other.cancel();
    await tester.pumpAndSettle();
    expect(route.animation!.value, progress);
    expect(route.navigator!.userGestureInProgress, isTrue);

    await drag.cancel();
    await tester.pumpAndSettle();
    expect(route.isCurrent, isTrue);
    expect(route.animation!.value, 1);
    expect(route.navigator!.userGestureInProgress, isFalse);
  }, variant: _ios);

  testWidgets('a page removed during its swipe ends the gesture',
      (tester) async {
    final TpPageRoute<void> route = await _openSettings(tester);
    final NavigatorState nav = route.navigator!;
    final TestGesture drag = await _slowDrag(tester);
    expect(nav.userGestureInProgress, isTrue);

    nav.removeRoute(route);
    await tester.pumpAndSettle();

    expect(nav.userGestureInProgress, isFalse,
        reason: 'the page below ignores touches during a gesture');
    expect(find.text('Conversations'), findsOneWidget);
    await drag.up();
  }, variant: _ios);

  testWidgets('a fling back to the edge keeps a page dragged past halfway',
      (tester) async {
    final TpPageRoute<void> route = await _openSettings(tester);
    final TestGesture drag = await _slowDrag(tester, distance: 300);
    expect(route.animation!.value, lessThan(0.5));
    for (int step = 1; step <= 4; step++) {
      await drag.moveBy(const Offset(-20, 0),
          timeStamp: Duration(milliseconds: 600 + step * 10));
    }
    expect(route.animation!.value, lessThan(0.5));
    await drag.up(timeStamp: const Duration(milliseconds: 642));
    await tester.pumpAndSettle();

    expect(route.isCurrent, isTrue);
    expect(route.animation!.value, 1);
  }, variant: _ios);

  testWidgets('a tap or an earlier swipe at the edge does not block the next',
      (tester) async {
    final TpPageRoute<void> route = await _openSettings(tester);
    await tester.tapAt(const Offset(8, 200));
    await tester.pumpAndSettle();
    await _release(tester, await _slowDrag(tester, distance: 100));
    expect(route.isCurrent, isTrue);

    await _release(tester, await _slowDrag(tester, distance: 260));

    expect(route.isActive, isFalse);
  }, variant: _ios);

  testWidgets('only the primary button swipes', (tester) async {
    final TpPageRoute<void> route = await _openSettings(tester);
    final TestGesture drag = await tester.startGesture(const Offset(8, 200),
        kind: PointerDeviceKind.mouse, buttons: kSecondaryButton);
    await drag.moveBy(const Offset(300, 0));
    await tester.pump();
    expect(route.animation!.value, 1);
    await drag.up();
  }, variant: _ios);
}
