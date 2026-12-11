import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:flutter/widgets.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/screens/settings/sections/audio_settings.dart';
import 'package:telepathy/screens/settings/sections/screenshare_settings.dart';
import 'package:telepathy/ui/ui.dart';

class AVSettings extends StatelessWidget {
  final BoxConstraints constraints;

  const AVSettings({super.key, required this.constraints});

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        AudioSettings(
          constraints: constraints,
        ),
        if (!kIsWeb && !Platform.isAndroid && !Platform.isIOS) ...[
          const SizedBox(height: 20),
          // The Material divider this replaced drew in the outline color.
          TpDivider(color: context.tp.colors.outline),
          const SizedBox(height: 20),
          ScreenshareSettings(
            constraints: constraints,
          ),
        ],
      ],
    );
  }
}
