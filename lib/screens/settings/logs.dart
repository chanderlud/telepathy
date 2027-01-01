import 'package:flutter/widgets.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/ui/ui.dart';

class LogsSettings extends StatefulWidget {
  final TextEditingController searchController;

  const LogsSettings({super.key, required this.searchController});

  @override
  State<LogsSettings> createState() => _LogsSettingsState();
}

class _LogsSettingsState extends State<LogsSettings> {
  @override
  Widget build(BuildContext context) {
    final filter = widget.searchController.text.isEmpty
        ? null
        : widget.searchController.text;
    final logs = console.getLogs(filter);

    return Column(
      children: [
        TpTextField(
          controller: widget.searchController,
          label: 'Search',
          onChanged: (_) => setState(() {}),
        ),
        const SizedBox(height: 20),
        ListView.builder(
          itemCount: logs.length,
          shrinkWrap: true,
          physics: const NeverScrollableScrollPhysics(),
          itemBuilder: (context, index) {
            final log = logs[index];
            return TpSelectableText(
              '${log.time} - ${log.type}: ${log.message}',
            );
          },
        ),
      ],
    );
  }
}
