import 'dart:async';

import 'package:flutter/widgets.dart' hide Overlay;
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/constants/overlay_constants.dart';
import 'package:telepathy/screens/settings/sections/overlay/color_picker_dialog.dart';
import 'package:telepathy/screens/settings/sections/overlay/overlay_position_widget.dart';
import 'package:telepathy/core/rust/overlay.dart';
import 'package:telepathy/ui/ui.dart';

class OverlaySettings extends StatefulWidget {
  const OverlaySettings({super.key});

  @override
  OverlaySettingsState createState() => OverlaySettingsState();
}

class OverlaySettingsState extends State<OverlaySettings> {
  bool overlayVisible = false;
  late final Overlay _overlay;
  late final StateController _stateController;
  late final NetworkSettingsController _networkSettingsController;

  @override
  void initState() {
    super.initState();
    _overlay = context.read<Overlay>();
    _stateController = context.read<StateController>();
    _networkSettingsController = context.read<NetworkSettingsController>();
  }

  Widget _colorPickerRow({
    required String label,
    required Color currentColor,
    required void Function(Color) onColorChanged,
  }) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(label, style: const TextStyle(fontSize: 18)),
        const SizedBox(height: 10),
        TpButton(
          label: 'Change',
          onPressed: () {
            colorPicker(context, onColorChanged, currentColor);
          },
        ),
      ],
    );
  }

  @override
  void dispose() {
    if (!_stateController.isCallActive) {
      unawaited(_overlay.hide_());
    }

    unawaited(_networkSettingsController.saveOverlayConfig());

    super.dispose();
  }

  bool get _canPreview =>
      !_stateController.isCallActive &&
      _networkSettingsController.overlayConfig.enabled;

  void _togglePreview() {
    // This section does not rebuild when a call starts, so the button can
    // still look enabled while the overlay belongs to a live call.
    if (!_canPreview) {
      setState(() {});
      return;
    }

    if (overlayVisible) {
      unawaited(_overlay.hide_());
    } else {
      unawaited(_overlay.show_());
    }

    setState(() {
      overlayVisible = !overlayVisible;
    });
  }

  @override
  Widget build(BuildContext context) {
    (int, int) size = _overlay.screenResolution();

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          children: [
            TpButton(
              label: overlayVisible ? 'Hide overlay' : 'Show overlay',
              onPressed: _canPreview ? _togglePreview : null,
              width: 90,
              height: 25,
            ),
            const SizedBox(width: 20),
            TpButton(
              label: _networkSettingsController.overlayConfig.enabled
                  ? 'Disable overlay'
                  : 'Enable overlay',
              onPressed: () async {
                final bool enable =
                    !_networkSettingsController.overlayConfig.enabled;
                if (enable) {
                  await _overlay.enable();
                } else {
                  await _overlay.disable();
                }
                _networkSettingsController.overlayConfig.enabled = enable;
                unawaited(_networkSettingsController.saveOverlayConfig());

                final bool show = enable && _stateController.isCallActive;
                if (show) {
                  unawaited(_overlay.show_());
                }
                // The system can take longer to switch than the section
                // stays open.
                if (mounted) {
                  setState(() {
                    overlayVisible = show;
                  });
                }
              },
              width: 110,
              height: 25,
            ),
          ],
        ),
        const SizedBox(height: 20),
        const Text('Font Size', style: TextStyle(fontSize: 18)),
        TpSlider(
            value:
                _networkSettingsController.overlayConfig.fontHeight.toDouble(),
            semanticLabel: 'Font Size',
            onChanged: (value) {
              unawaited(_overlay.setFontHeight(height: value.round()));
              _networkSettingsController.overlayConfig.fontHeight =
                  value.round();
              unawaited(_networkSettingsController.saveOverlayConfig());
              setState(() {});
            },
            min: 0,
            max: maxOverlayFontHeight.toDouble()),
        const SizedBox(height: 15),
        Row(
          children: [
            _colorPickerRow(
              label: 'Background Color',
              currentColor:
                  _networkSettingsController.overlayConfig.backgroundColor,
              onColorChanged: (Color color) {
                unawaited(_overlay.setBackgroundColor(
                    backgroundColor: color.toARGB32()));
                _networkSettingsController.overlayConfig.backgroundColor =
                    color;
                unawaited(_networkSettingsController.saveOverlayConfig());
                setState(() {});
              },
            ),
            const SizedBox(width: 40),
            _colorPickerRow(
              label: 'Primary Font Color',
              currentColor: _networkSettingsController.overlayConfig.fontColor,
              onColorChanged: (Color color) {
                unawaited(_overlay.setFontColor(fontColor: color.toARGB32()));
                _networkSettingsController.overlayConfig.fontColor = color;
                unawaited(_networkSettingsController.saveOverlayConfig());
                setState(() {});
              },
            ),
          ],
        ),
        const SizedBox(height: 35),
        if (size.$1 > 0 && size.$2 > 0)
          OverlayPositionWidget(
            realMaxX: size.$1.toDouble(),
            realMaxY: size.$2.toDouble(),
          ),
      ],
    );
  }
}
