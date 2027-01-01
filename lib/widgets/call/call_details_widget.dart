import 'dart:math' as math;

import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/widgets/call/room_details_widget.dart';
import 'package:telepathy/widgets/call/room_member_row.dart';
import 'package:telepathy/widgets/meters/index.dart';
import 'package:telepathy/ui/ui.dart';

class CallDetailsWidget extends StatelessWidget {
  const CallDetailsWidget({super.key});

  @override
  Widget build(BuildContext context) {
    return LayoutBuilder(
        builder: (BuildContext context, BoxConstraints constraints) {
      // The loss chart is the only part that can go when the card is too short. Text
      // that is too large even then scrolls.
      final double textScale =
          math.max(1, MediaQuery.textScalerOf(context).scale(14) / 14);
      final bool showChart = constraints.maxHeight >= 240 * textScale;
      final double verticalPadding = showChart ? 15.0 : 11.0;

      final Widget content = Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (showChart) ...[
            Flexible(
              fit: FlexFit.loose,
              child: RepaintBoundary(
                child: Selector<StatisticsController, int>(
                  selector: (context, c) => c.lossWindowVersion,
                  builder: (context, version, child) {
                    final controller = context.read<StatisticsController>();
                    return GradientMiniLineChart(
                      values: controller.lossWindow,
                      version: version,
                      maxValue: controller.lossWindowMax,
                      strokeWidth: 2,
                    );
                  },
                ),
              ),
            ),
            const SizedBox(height: 6),
          ],
          Text('Input level', style: context.tp.type.strong),
          const SizedBox(height: 7),
          RepaintBoundary(
            child: Selector<StatisticsController, double>(
              selector: (context, c) => c.inputLevel,
              builder: (context, inputLevel, child) {
                return AudioLevel(level: inputLevel, numRectangles: 20);
              },
            ),
          ),
          const SizedBox(height: 9),
          Text('Output level', style: context.tp.type.strong),
          const SizedBox(height: 7),
          RepaintBoundary(
            child: Selector<StatisticsController, double>(
              selector: (context, c) => c.outputLevel,
              builder: (context, outputLevel, child) {
                return AudioLevel(level: outputLevel, numRectangles: 20);
              },
            ),
          ),
          const SizedBox(height: 12),
          const _ConnectionSummary(),
        ],
      );

      return TpSurface(
        padding: EdgeInsets.symmetric(
          vertical: verticalPadding,
          horizontal: 20.0,
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Consumer<StateController>(builder:
                (BuildContext context, StateController stateController, _) {
              return Text(
                  '${stateController.activeRoom != null ? "Room" : "Call"} ${stateController.status.toLowerCase()}',
                  style: context.tp.type.heading);
            }),
            const SizedBox(height: 8),
            Expanded(
              child:
                  showChart ? content : SingleChildScrollView(child: content),
            ),
          ],
        ),
      );
    });
  }
}

/// The latency and traffic on one line, which shrinks when long numbers or large
/// text leave it no room.
class _ConnectionSummary extends StatelessWidget {
  const _ConnectionSummary();

  static const double _iconSize = 20;

  @override
  Widget build(BuildContext context) => LayoutBuilder(
        builder: (BuildContext context, BoxConstraints constraints) =>
            FittedBox(
          fit: BoxFit.scaleDown,
          child: ConstrainedBox(
            constraints: BoxConstraints(minWidth: constraints.maxWidth),
            child: Row(
              mainAxisAlignment: MainAxisAlignment.spaceBetween,
              mainAxisSize: MainAxisSize.min,
              children: [
                Selector<StateController, bool>(
                  selector: (context, c) => c.activeRoom != null,
                  builder: (context, inRoom, child) => inRoom
                      ? const RoomLatencyLabel(iconSize: _iconSize)
                      : child!,
                  child: Selector<StatisticsController, int>(
                    selector: (context, c) => c.latency,
                    builder: (context, latency, child) =>
                        LatencyLabel(latency: latency, iconSize: _iconSize),
                  ),
                ),
                const SizedBox(width: 12),
                const TrafficLabels(iconSize: _iconSize),
              ],
            ),
          ),
        ),
      );
}
