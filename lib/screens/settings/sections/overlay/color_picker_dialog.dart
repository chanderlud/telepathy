import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/ui.dart';

void colorPicker(
  BuildContext context,
  void Function(Color) changeColor,
  Color currentColor,
) {
  unawaited(showTpDialog<void>(
    context: context,
    builder: (BuildContext context) {
      return TpDialog(
        title: const Text('Pick a color'),
        content: TpColorPicker(
          pickerColor: currentColor,
          onColorChanged: changeColor,
        ),
        actions: <Widget>[
          TpButton(
            label: 'Close',
            onPressed: () {
              Navigator.of(context).pop();
            },
          ),
        ],
      );
    },
  ));
}
