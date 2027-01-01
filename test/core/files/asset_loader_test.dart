import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/files/asset_loader.dart';

import '../../support/scripted_backend.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late List<String> loaded;

  setUp(() {
    loaded = <String>[];
    stubRootBundle((String key) async {
      loaded.add(key);
      return ByteData.sublistView(Uint8List.fromList(<int>[7, 8, 9]));
    });
  });

  test('sounds and other assets are read from their folders', () async {
    expect(await readSeaBytes('connected'), <int>[7, 8, 9]);
    expect(await readAssetBytes('models/Hogwash.rnn'), <int>[7, 8, 9]);
    expect(loaded,
        <String>['assets/sounds/connected.sea', 'assets/models/Hogwash.rnn']);
  });

  test('a sound is loaded once, and again after a load that failed', () async {
    bool online = false;
    stubRootBundle((String key) async {
      loaded.add(key);
      return online ? ByteData.sublistView(Uint8List.fromList([7])) : null;
    });
    await expectLater(readSeaBytes('mute'), throwsFlutterError);

    online = true;
    expect(await readSeaBytes('mute'), <int>[7]);
    expect(await readSeaBytes('mute'), <int>[7]);

    expect(
        loaded, <String>['assets/sounds/mute.sea', 'assets/sounds/mute.sea']);
  });
}
