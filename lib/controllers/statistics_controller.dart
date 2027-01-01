import 'dart:collection';
import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:telepathy/core/formatting.dart';
import 'package:telepathy/core/types.dart';

class StatisticsController extends ChangeNotifier {
  static const int lossWindowSize = 100;

  Statistics? _statistics;
  Map<String, MemberStatistics> _members = const <String, MemberStatistics>{};
  final ListQueue<int> _lossWindow = ListQueue<int>(lossWindowSize)
    ..addAll(List<int>.filled(lossWindowSize, 0));

  int _lossWindowVersion = 0;
  int _cachedLossWindowMax = 1;

  List<int> get lossWindow => _lossWindow.toList();

  int get lossWindowVersion => _lossWindowVersion;

  int get lossWindowMax => _cachedLossWindowMax;

  int get latency => _statistics?.latency.toInt() ?? 0;

  /// The connection to a member of the current room, and null for one who is
  /// not connected.
  MemberStatistics? member(String peerId) => _members[peerId];

  /// The highest latency of a room's members, and null until one was measured.
  int? get roomLatency =>
      _members.values.any((MemberStatistics m) => m.latency != null)
          ? latency
          : null;

  double get inputLevel => _statistics?.inputLevel ?? 0;

  double get outputLevel => _statistics?.outputLevel ?? 0;

  String get upload => formatBandwidth(_statistics?.uploadBandwidth.toInt());

  String get download =>
      formatBandwidth(_statistics?.downloadBandwidth.toInt());

  void setStatistics(Statistics statistics) {
    final int loss = statistics.loss.toInt();
    final int removed = _lossWindow.removeFirst();
    _lossWindow.add(loss);

    if (loss > _cachedLossWindowMax) {
      _cachedLossWindowMax = loss;
    } else if (removed == _cachedLossWindowMax) {
      _cachedLossWindowMax = max(1, _lossWindow.reduce(max));
    }

    _lossWindowVersion++;
    _statistics = statistics;
    _members = <String, MemberStatistics>{
      for (final MemberStatistics member in statistics.members)
        member.peerId: member,
    };
    notifyListeners();
  }
}
