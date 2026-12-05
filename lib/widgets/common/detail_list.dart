import 'package:flutter/widgets.dart';
import 'package:telepathy/core/theme/tokens.dart';

/// One labeled value in a [DetailList].
class DetailEntry {
  const DetailEntry(this.label, this.value, {this.monospace = false});

  final String label;
  final String value;

  /// Render the value in a monospace font, for identifiers and protocol names.
  final bool monospace;
}

/// Labels and values in two aligned columns.
class DetailList extends StatelessWidget {
  const DetailList({super.key, required this.entries});

  final List<DetailEntry> entries;

  @override
  Widget build(BuildContext context) {
    return Table(
      columnWidths: const {
        0: IntrinsicColumnWidth(),
        1: FlexColumnWidth(),
      },
      defaultVerticalAlignment: TableCellVerticalAlignment.baseline,
      textBaseline: TextBaseline.alphabetic,
      children: [
        for (final DetailEntry entry in entries)
          TableRow(children: [
            Padding(
              padding: const EdgeInsets.only(right: 14, bottom: 6),
              child: Text(entry.label, style: TelepathyText.caption),
            ),
            Padding(
              padding: const EdgeInsets.only(bottom: 6),
              child: Text(
                entry.value,
                style: entry.monospace
                    ? TelepathyText.mono
                    : TelepathyText.body.copyWith(fontSize: 13),
              ),
            ),
          ]),
      ],
    );
  }
}
