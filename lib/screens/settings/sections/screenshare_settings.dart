import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/core/constants/audio_constants.dart'
    as audio_constants;
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/ui/ui.dart';

class ScreenshareSettings extends StatefulWidget {
  final BoxConstraints constraints;

  const ScreenshareSettings({
    super.key,
    required this.constraints,
  });

  @override
  State<ScreenshareSettings> createState() => _ScreenshareSettingsState();
}

class _ScreenshareSettingsState extends State<ScreenshareSettings> {
  Capabilities? _capabilities;
  RecordingConfig? _recordingConfig;
  TemporaryConfig? _temporaryConfig;
  bool _loading = false;

  @override
  void initState() {
    super.initState();

    final networkSettingsController = context.read<NetworkSettingsController>();

    var capabilitiesFuture =
        networkSettingsController.screenshareConfig.capabilities();
    var recordingConfigFuture =
        networkSettingsController.screenshareConfig.recordingConfig();

    unawaited(Future.wait([capabilitiesFuture, recordingConfigFuture])
        .then((List<dynamic> results) {
      if (!mounted) return;
      _capabilities = results[0];
      _recordingConfig = results[1];
      setState(() {});
    }));
  }

  void initTemporaryConfig(
      String? encoder, String? device, int? bitrate, int? framerate) {
    final captureDevice = device ??
        _recordingConfig?.device() ??
        _capabilities?.devices().firstOrNull;
    if (captureDevice == null) return;
    setState(() {
      _temporaryConfig = TemporaryConfig(
          encoder: encoder ?? defaultEncoder(),
          device: captureDevice,
          bitrate: bitrate ?? defaultBitrate(),
          framerate: framerate ?? defaultFramerate(),
          height: _recordingConfig?.height());
    });
  }

  String defaultEncoder() {
    return _recordingConfig?.encoder() ??
        _capabilities?.encoders().firstOrNull ??
        'h264';
  }

  int defaultBitrate() {
    return _recordingConfig?.bitrate() ?? 2000000;
  }

  int defaultFramerate() {
    return _recordingConfig?.framerate() ?? 30;
  }

  @override
  Widget build(BuildContext context) {
    var encoders = _capabilities?.encoders() ?? [];
    var devices = _capabilities?.devices() ?? [];
    final canCapture = devices.isNotEmpty && encoders.isNotEmpty;
    // A finished save fills the form again, so nothing can be chosen while the
    // backend checks one.
    final bool canEdit = canCapture && !_loading;

    double width = widget.constraints.maxWidth < 650
        ? widget.constraints.maxWidth
        : (widget.constraints.maxWidth - 20) / 2;

    int currentBitrate = _temporaryConfig?.bitrate ??
        _recordingConfig?.bitrate() ??
        defaultBitrate();

    double bitrateValue = currentBitrate
        .clamp(audio_constants.minBitrate, audio_constants.maxBitrate)
        .toDouble();

    int currentFramerate = _temporaryConfig?.framerate ??
        _recordingConfig?.framerate() ??
        defaultFramerate();

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        const Text(
          'Screenshare Options',
          style: TextStyle(fontSize: 20),
        ),
        if (_capabilities != null && !canCapture)
          const Text('Screen capture is unavailable on this device.'),
        const SizedBox(height: 17),
        Wrap(
          spacing: 20,
          runSpacing: 20,
          children: [
            TpSelect<String>(
              label: 'Encoder',
              enabled: canEdit,
              items: encoders
                  .map((d) => TpSelectItem(value: d, label: d))
                  .toList(),
              value: _recordingConfig?.encoder() ?? encoders.firstOrNull,
              onSelected: (String value) {
                if (_temporaryConfig == null) {
                  initTemporaryConfig(value, null, null, null);
                } else {
                  setState(() {
                    _temporaryConfig!.encoder = value;
                  });
                }
              },
              width: width,
            ),
            TpSelect<String>(
              label: 'Capture Device',
              enabled: canEdit,
              items:
                  devices.map((d) => TpSelectItem(value: d, label: d)).toList(),
              value: _recordingConfig?.device() ?? devices.firstOrNull,
              onSelected: (String value) {
                if (_temporaryConfig == null) {
                  initTemporaryConfig(null, value, null, null);
                } else {
                  setState(() {
                    _temporaryConfig!.device = value;
                  });
                }
              },
              width: width,
            )
          ],
        ),
        const SizedBox(height: 20),
        TpSelect<String>(
          label: 'Framerate (FPS)',
          enabled: canEdit,
          items: const [
            TpSelectItem(value: '15', label: '15 FPS'),
            TpSelectItem(value: '30', label: '30 FPS'),
            TpSelectItem(value: '60', label: '60 FPS'),
            TpSelectItem(value: '120', label: '120 FPS'),
          ],
          value: currentFramerate.toString(),
          onSelected: (String value) {
            final int fps = int.tryParse(value) ?? defaultFramerate();

            if (_temporaryConfig == null) {
              initTemporaryConfig(null, null, null, fps);
            } else {
              setState(() {
                _temporaryConfig!.framerate = fps;
              });
            }
          },
          width: width,
        ),
        const SizedBox(height: 20),
        Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            const Text(
              'Bitrate',
              style: TextStyle(fontSize: 16),
            ),
            TpSlider(
              min: audio_constants.minBitrate.toDouble(),
              max: audio_constants.maxBitrate.toDouble(),
              value: bitrateValue,
              label: '${(bitrateValue / 1000000).round()}mbps',
              semanticLabel: 'Bitrate',
              onChanged: !canEdit
                  ? null
                  : (double value) {
                      final int newBitrate = value.round();

                      if (_temporaryConfig == null) {
                        initTemporaryConfig(null, null, newBitrate, null);
                      } else {
                        setState(() {
                          _temporaryConfig!.bitrate = newBitrate;
                        });
                      }
                    },
            ),
          ],
        ),
        const SizedBox(height: 20),
        TpButton(
            label: _loading ? 'Verifying' : 'Save',
            onPressed: !canEdit || _temporaryConfig == null
                ? null
                : () async {
                    if (_loading) return;

                    setState(() {
                      _loading = true;
                    });

                    final networkSettingsController =
                        context.read<NetworkSettingsController>();

                    try {
                      await networkSettingsController.screenshareConfig
                          .updateRecordingConfig(
                              encoder: _temporaryConfig!.encoder,
                              device: _temporaryConfig!.device,
                              bitrate: _temporaryConfig!.bitrate,
                              framerate: _temporaryConfig!.framerate,
                              height: _temporaryConfig!.height);
                    } on DartError catch (e) {
                      // The check can outlast the page.
                      if (!context.mounted) return;
                      setState(() {
                        _loading = false;
                      });

                      showErrorDialog(
                          context, 'Error in Encoder Selection', e.message);

                      return;
                    }

                    unawaited(
                        networkSettingsController.saveScreenshareConfig());
                    // The form fills an edit from this copy, so an old one
                    // would undo this save with the next.
                    final RecordingConfig? stored =
                        await networkSettingsController.screenshareConfig
                            .recordingConfig();
                    if (!context.mounted) return;
                    setState(() {
                      _recordingConfig = stored;
                      _temporaryConfig = null;
                      _loading = false;
                    });
                  }),
      ],
    );
  }
}
