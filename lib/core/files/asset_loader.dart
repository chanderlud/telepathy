import 'package:flutter/services.dart';

/// Keeps the bytes, because on the web every load of an asset asks the server.
Future<List<int>> readSeaBytes(String assetName) {
  return rootBundle.loadStructuredBinaryData(
      'assets/sounds/$assetName.sea', Uint8List.sublistView);
}

Future<List<int>> readAssetBytes(String assetName) async {
  final ByteData data = await rootBundle.load('assets/$assetName');
  final List<int> bytes = data.buffer.asUint8List();
  return bytes;
}
