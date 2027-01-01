import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/meters/index.dart';

/// The latency to the member with the slowest connection.
class RoomLatencyLabel extends StatelessWidget {
  final double iconSize;

  const RoomLatencyLabel({super.key, this.iconSize = 24});

  @override
  Widget build(BuildContext context) => TpTooltip(
        message: 'Highest latency in the room',
        child: Selector<StatisticsController, int?>(
          selector: (_, StatisticsController statistics) =>
              statistics.roomLatency,
          builder: (_, int? latency, __) =>
              LatencyLabel(latency: latency, prefix: 'Max', iconSize: iconSize),
        ),
      );
}

/// What was sent and received in the current call or room.
class TrafficLabels extends StatelessWidget {
  final double iconSize;

  const TrafficLabels({super.key, this.iconSize = 24});

  @override
  Widget build(BuildContext context) {
    Widget total(String icon, String semanticLabel,
            String Function(StatisticsController) value) =>
        Row(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            TpIcon(icon, size: iconSize, semanticLabel: semanticLabel),
            SizedBox(width: context.tp.space.xs),
            Selector<StatisticsController, String>(
              selector: (_, StatisticsController statistics) =>
                  value(statistics),
              builder: (BuildContext context, String value, _) =>
                  Text(value, style: context.tp.type.small),
            ),
          ],
        );

    return Row(
      mainAxisSize: MainAxisSize.min,
      children: <Widget>[
        total(TpIcons.upload, 'Upload icon',
            (StatisticsController statistics) => statistics.upload),
        SizedBox(width: context.tp.space.lg),
        total(TpIcons.download, 'Download icon',
            (StatisticsController statistics) => statistics.download),
      ],
    );
  }
}
