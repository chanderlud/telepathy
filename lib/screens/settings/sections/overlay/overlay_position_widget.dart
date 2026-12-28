import 'dart:async';
import 'dart:math' show max;

import 'package:flutter/widgets.dart' hide Overlay;
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/overlay.dart';
import 'package:telepathy/models/overlay_config.dart';
import 'package:telepathy/ui/ui.dart';

class OverlayPositionWidget extends StatefulWidget {
  final double realMaxX;
  final double realMaxY;

  const OverlayPositionWidget(
      {super.key, required this.realMaxX, required this.realMaxY});

  @override
  OverlayPositionWidgetState createState() => OverlayPositionWidgetState();
}

class OverlayPositionWidgetState extends State<OverlayPositionWidget> {
  late double _maxX;
  late double _maxY;
  late double _x;
  late double _y;
  late double _width;
  late double _height;

  @override
  void initState() {
    super.initState();

    _maxX = 650.0;
    _updatePositions();
  }

  void _updatePositions() {
    final networkSettingsController = context.read<NetworkSettingsController>();

    _maxY = _maxX / (widget.realMaxX / widget.realMaxY);

    final OverlayConfig config = networkSettingsController.overlayConfig;
    // A place saved for a larger screen is shown at the edge of this one, where
    // the box can still be grabbed.
    _width = (config.width / widget.realMaxX * _maxX).clamp(10, _maxX);
    _height = (config.height / widget.realMaxY * _maxY).clamp(10, _maxY);
    _x = (config.x / widget.realMaxX * _maxX).clamp(0, _maxX - _width);
    _y = (config.y / widget.realMaxY * _maxY).clamp(0, _maxY - _height);
  }

  void _updateOverlay() {
    final overlay = context.read<Overlay>();
    final networkSettingsController = context.read<NetworkSettingsController>();

    double realX = _x / _maxX * widget.realMaxX;
    double realY = _y / _maxY * widget.realMaxY;
    double realWidth = _width / _maxX * widget.realMaxX;
    double realHeight = _height / _maxY * widget.realMaxY;

    unawaited(overlay.moveOverlay(
      x: realX.round(),
      y: realY.round(),
      width: realWidth.round(),
      height: realHeight.round(),
    ));

    networkSettingsController.overlayConfig.x = realX;
    networkSettingsController.overlayConfig.y = realY;
    networkSettingsController.overlayConfig.width = realWidth;
    networkSettingsController.overlayConfig.height = realHeight;
  }

  void _onDragUpdate(DragUpdateDetails details) {
    setState(() {
      _x += details.delta.dx;
      _y += details.delta.dy;

      if (_x < 0) {
        _x = 0;
      } else if (_x + _width > _maxX) {
        _x = _maxX - _width;
      }

      if (_y < 0) {
        _y = 0;
      } else if (_y + _height > _maxY) {
        _y = _maxY - _height;
      }

      _updateOverlay();
    });
  }

  void _onResizeUpdate(DragUpdateDetails details) {
    setState(() {
      _width += details.delta.dx;
      _height += details.delta.dy;

      if (_width + _x > _maxX) {
        _width = _maxX - _x;
      } else if (_width < 10) {
        _width = 10;
      }

      if (_height + _y > _maxY) {
        _height = _maxY - _y;
      } else if (_height < 10) {
        _height = 10;
      }

      _updateOverlay();
    });
  }

  @override
  Widget build(BuildContext context) {
    final networkSettingsController = context.read<NetworkSettingsController>();

    return LayoutBuilder(
      builder: (context, constraints) {
        _maxX = constraints.maxWidth;
        _updatePositions();

        return Container(
          decoration: BoxDecoration(
            border: Border.all(color: context.tp.colors.bgSunken, width: 2),
            color: context.tp.colors.bgApp,
          ),
          height: _maxY,
          child: Stack(
            children: [
              Positioned(
                left: _x,
                top: _y,
                child: GestureDetector(
                  onPanUpdate: _onDragUpdate,
                  onPanStart: (_) {},
                  onPanEnd: (_) =>
                      unawaited(networkSettingsController.saveOverlayConfig()),
                  child: Container(
                      decoration: BoxDecoration(
                        color: networkSettingsController
                            .overlayConfig.backgroundColor,
                        border: Border.all(
                            color: context.tp.colors.accentHover, width: 2),
                      ),
                      child: MouseRegion(
                        cursor: SystemMouseCursors.move,
                        child: SizedBox(
                          width: _width,
                          height: _height,
                        ),
                      )),
                ),
              ),
              Positioned(
                // A small box keeps its top left half free to be dragged by.
                left: _x + max(_width - 10, _width / 2),
                top: _y + max(_height - 10, _height / 2),
                child: GestureDetector(
                  onPanUpdate: _onResizeUpdate,
                  onPanStart: (_) {},
                  onPanEnd: (_) =>
                      unawaited(networkSettingsController.saveOverlayConfig()),
                  child: const MouseRegion(
                    cursor: SystemMouseCursors.resizeDownRight,
                    child: SizedBox(
                      width: 20,
                      height: 20,
                    ),
                  ),
                ),
              ),
            ],
          ),
        );
      },
    );
  }
}
