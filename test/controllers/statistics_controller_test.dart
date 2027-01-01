import 'dart:math';

import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/controllers/statistics_controller.dart';
import 'package:telepathy/core/types.dart';

Statistics _sample({
  int loss = 0,
  int latency = 0,
  double inputLevel = 0,
  double outputLevel = 0,
  int upload = 0,
  int download = 0,
  List<MemberStatistics> members = const <MemberStatistics>[],
}) =>
    Statistics(
      inputLevel: inputLevel,
      outputLevel: outputLevel,
      latency: BigInt.from(latency),
      uploadBandwidth: BigInt.from(upload),
      downloadBandwidth: BigInt.from(download),
      loss: BigInt.from(loss),
      members: members,
    );

void main() {
  test('the loss window keeps its size and always ends with the newest sample',
      () {
    final StatisticsController controller = StatisticsController();
    expect(controller.lossWindow,
        List<int>.filled(StatisticsController.lossWindowSize, 0));

    for (int loss = 1; loss <= 250; loss++) {
      controller.setStatistics(_sample(loss: loss));
      expect(controller.lossWindow, hasLength(100), reason: 'after $loss');
      expect(controller.lossWindow.last, loss);
    }
    expect(controller.lossWindow.first, 151,
        reason: 'the oldest sample is the one that leaves');
  });

  test('the scale follows the largest loss in the window and never drops to 0',
      () {
    final StatisticsController controller = StatisticsController();
    expect(controller.lossWindowMax, 1);

    void feed(int loss) {
      controller.setStatistics(_sample(loss: loss));
      expect(
          controller.lossWindowMax, max(1, controller.lossWindow.reduce(max)),
          reason: 'after a sample of $loss');
    }

    feed(9);
    expect(controller.lossWindowMax, 9);
    for (int i = 0; i < 99; i++) {
      feed(0);
    }
    expect(controller.lossWindowMax, 9,
        reason: 'the spike is the oldest sample');

    // The spike leaves in the same update that brings a smaller loss.
    feed(3);
    expect(controller.lossWindowMax, 3);
    feed(3);
    feed(7);
    for (int i = 0; i < 100; i++) {
      feed(0);
    }
    expect(controller.lossWindowMax, 1, reason: 'a quiet window');
  });

  test('every sample notifies and moves the version on', () {
    final StatisticsController controller = StatisticsController();
    int notifications = 0;
    controller.addListener(() => notifications++);

    controller.setStatistics(_sample());
    controller.setStatistics(_sample());

    expect(notifications, 2);
    expect(controller.lossWindowVersion, 2);
  });

  test('levels, latency and bandwidth come from the newest sample', () {
    final StatisticsController controller = StatisticsController();
    expect(controller.latency, 0);
    expect(controller.inputLevel, 0);
    expect(controller.outputLevel, 0);
    expect(controller.upload, '?');
    expect(controller.download, '?');

    controller.setStatistics(_sample(
      latency: 42,
      inputLevel: 0.25,
      outputLevel: 0.75,
      upload: 12340,
      download: 2500000,
    ));

    expect(controller.latency, 42);
    expect(controller.inputLevel, 0.25);
    expect(controller.outputLevel, 0.75);
    expect(controller.upload, '12.3 KB');
    expect(controller.download, '2.50 MB');
  });

  test('a room has the latency of its members once one was measured', () {
    final StatisticsController controller = StatisticsController();
    MemberStatistics member(String peerId, int? latency) => MemberStatistics(
          peerId: peerId,
          latency: latency == null ? null : BigInt.from(latency),
          uploadBandwidth: BigInt.from(1200),
          downloadBandwidth: BigInt.from(900),
        );
    expect(controller.roomLatency, isNull);

    controller.setStatistics(
        _sample(members: <MemberStatistics>[member('peer-ada', null)]));
    expect(controller.roomLatency, isNull);
    expect(controller.member('peer-ada'), member('peer-ada', null));

    // A local network can have a latency below a millisecond.
    controller.setStatistics(
        _sample(members: <MemberStatistics>[member('peer-ada', 0)]));
    expect(controller.roomLatency, 0);

    controller.setStatistics(_sample(latency: 87, members: <MemberStatistics>[
      member('peer-ada', 24),
      member('peer-grace', 87),
    ]));
    expect(controller.roomLatency, 87);

    controller.setStatistics(_sample());
    expect(controller.roomLatency, isNull);
    expect(controller.member('peer-ada'), isNull);
  });
}
