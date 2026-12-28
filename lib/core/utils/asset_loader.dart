import 'package:flutter/services.dart';

Future<List<int>> readSeaBytes(String assetName) {
  return readAssetBytes('sounds/$assetName.sea');
}

Future<List<int>> readAssetBytes(String assetName) async {
  final ByteData data = await rootBundle.load('assets/$assetName');
  final List<int> bytes = data.buffer.asUint8List();
  return bytes;
}
