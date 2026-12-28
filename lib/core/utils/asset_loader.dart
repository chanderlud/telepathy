import 'package:flutter/services.dart';
import 'package:telepathy/core/rust/flutter.dart';

Future<List<int>> readSeaBytes(String assetName) {
  return readAssetBytes('sounds/$assetName.sea');
}

Future<List<int>> readAssetBytes(String assetName) async {
  final ByteData data = await rootBundle.load('assets/$assetName');
  final List<int> bytes = data.buffer.asUint8List();
  return bytes;
}

int _modelChoices = 0;

/// Null and Vanilla select the built-in model. The one chosen last is used,
/// even when an earlier one takes longer to load.
Future<void> updateDenoiseModel(String? model, Telepathy telepathy) async {
  final int choice = ++_modelChoices;
  Uint8List? bytes;
  if (model != null && model != 'Vanilla') {
    bytes = Uint8List.fromList(await readAssetBytes('models/$model.rnn'));
    if (choice != _modelChoices) return;
  }
  await telepathy.setModel(model: bytes);
}
