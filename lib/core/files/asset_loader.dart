import 'package:flutter/services.dart';

/// Keeps the bytes, because on the web every load of an asset asks the server.
Future<List<int>> readSeaBytes(String assetName) {
  return rootBundle.loadStructuredBinaryData(
      'assets/sounds/$assetName.sea', Uint8List.sublistView);
}

Future<Uint8List> readAssetBytes(String assetName) async {
  final ByteData data = await rootBundle.load('assets/$assetName');
  return Uint8List.sublistView(data);
}
