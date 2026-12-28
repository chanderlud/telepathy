import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/widgets/contacts/snap_scroll_physics.dart';

void main() {
  const SnapScrollPhysics physics = SnapScrollPhysics(itemExtent: 50);

  FixedScrollMetrics at(double pixels) => FixedScrollMetrics(
        minScrollExtent: 0,
        maxScrollExtent: 500,
        pixels: pixels,
        viewportDimension: 200,
        axisDirection: AxisDirection.down,
        devicePixelRatio: 1,
      );

  /// Where a list let go at [pixels] with [velocity] comes to rest, or null
  /// when it stays where it is.
  double? restingPlace(double pixels, double velocity) =>
      physics.createBallisticSimulation(at(pixels), velocity)?.x(0);

  test('a list let go at rest snaps to the nearest row', () {
    expect(restingPlace(120, 0), 100);
    expect(restingPlace(130, 0), 150);
    expect(restingPlace(100, 0), isNull, reason: 'it is on a row already');

    final Simulation snap = physics.createBallisticSimulation(at(120), 0)!;
    expect(snap.isDone(0), isTrue, reason: 'the jump takes no time');
    expect(snap.dx(0), 0);
  });

  test('a fling carries the list to the next row in its direction', () {
    // At a device pixel ratio of 1 a list counts as moving above 20 px/s.
    expect(restingPlace(110, 21), 150);
    expect(restingPlace(110, 20), 100);
    expect(restingPlace(140, -21), 100);
    expect(restingPlace(140, -20), 150);
  });

  test('the ends of the list are left to the parent physics', () {
    expect(restingPlace(0, -100), isNull);
    expect(restingPlace(500, 100), isNull);

    final SnapScrollPhysics bouncing =
        physics.applyTo(const BouncingScrollPhysics());
    expect(bouncing.itemExtent, 50);
    // The parent's spring starts where the list is. A snap would start on a
    // row.
    expect(bouncing.createBallisticSimulation(at(510), 0)!.x(0), 510);
    expect(bouncing.createBallisticSimulation(at(-10), 0)!.x(0), -10);
  });
}
