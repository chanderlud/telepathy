import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/updates/update_checker.dart';

void main() {
  group('UpdateChecker.check', () {
    test('returns the version when GitHub has a newer version', () async {
      final checker = UpdateChecker(
        client: MockClient((request) async {
          expect(request.headers['user-agent'], 'Telepathy-Update-Checker');
          return http.Response(
            '{"tag_name":"v2.9.0"}',
            200,
          );
        }),
        installedVersion: () async => '2.8.1',
      );

      final result = await checker.check();

      expect(result.failed, isFalse);
      expect(result.availableVersion, 'v2.9.0');
    });

    test('returns up to date when installed version matches', () async {
      final checker = UpdateChecker(
        client: MockClient(
          (_) async => http.Response(
            '{"tag_name":"v2.8.1"}',
            200,
          ),
        ),
        installedVersion: () async => '2.8.1',
      );

      final result = await checker.check();

      expect(result.failed, isFalse);
      expect(result.availableVersion, isNull);
    });

    test('returns failure for a GitHub API error', () async {
      final checker = UpdateChecker(
        client: MockClient((_) async => http.Response('rate limited', 403)),
        installedVersion: () async => '2.8.1',
      );

      final result = await checker.check();

      expect(result.failed, isTrue);
      expect(result.availableVersion, isNull);
    });

    test('returns failure for malformed release data', () async {
      final checker = UpdateChecker(
        client:
            MockClient((_) async => http.Response('{"name":"Latest"}', 200)),
        installedVersion: () async => '2.8.1',
      );

      final result = await checker.check();

      expect(result.failed, isTrue);
      expect(result.availableVersion, isNull);
    });

    test('says what went wrong, and logs it', () async {
      Future<String?> errorFor(http.Client client) async {
        final result = await UpdateChecker(
          client: client,
          installedVersion: () async => '2.8.1',
        ).check();
        expect(result.availableVersion, isNull);
        return result.error;
      }

      expect(
          await errorFor(
              MockClient((_) async => http.Response('rate limited', 403))),
          'GitHub API returned HTTP 403');
      expect(
          await errorFor(MockClient(
              (_) async => http.Response('{"tag_name":"v9.0.0"}', 500))),
          'GitHub API returned HTTP 500',
          reason: 'the body of an error is not read as a release');
      expect(
          await errorFor(
              MockClient((_) async => http.Response('["v9.0.0"]', 200))),
          'GitHub API returned an unexpected response');
      expect(
          await errorFor(
              MockClient((_) async => http.Response('{"tag_name":9}', 200))),
          'GitHub release data has no version');
      expect(
          await errorFor(MockClient(
              (_) async => throw http.ClientException('no route to host'))),
          startsWith('Update check failed: '));

      expect(
          console.logs.where((Log log) =>
              log.type == 'warning' &&
              log.message == 'GitHub release data has no version'),
          isNotEmpty);
    });

    test('closes a client it opened itself', () async {
      final _ClosingClient client = _ClosingClient();

      await http.runWithClient(
        () => UpdateChecker(installedVersion: () async => '2.8.1').check(),
        () => client,
      );

      expect(client.closed, isTrue);
    });

    test('leaves a client it was given open', () async {
      final _ClosingClient client = _ClosingClient();

      final result = await UpdateChecker(
        client: client,
        installedVersion: () async => '2.8.1',
      ).check();

      expect(result.availableVersion, 'v2.9.0');
      expect(client.closed, isFalse);
    });
  });

  group('UpdateChecker.isNewerVersion', () {
    test('detects newer major, minor, and patch versions', () {
      expect(UpdateChecker.isNewerVersion('v3.0.0', '2.8.1'), isTrue);
      expect(UpdateChecker.isNewerVersion('v2.9.0', '2.8.1'), isTrue);
      expect(UpdateChecker.isNewerVersion('v2.8.2', '2.8.1'), isTrue);
    });

    test('does not report equal or older versions as newer', () {
      expect(UpdateChecker.isNewerVersion('v2.8.1', '2.8.1'), isFalse);
      expect(UpdateChecker.isNewerVersion('v2.8.0', '2.8.1'), isFalse);
      expect(UpdateChecker.isNewerVersion('v1.12.9', '2.0.0'), isFalse);
    });

    test('pads missing segments and handles odd segments', () {
      expect(UpdateChecker.isNewerVersion('v2.9', '2.8.1'), isTrue);
      expect(UpdateChecker.isNewerVersion('2.8', '2.8.0'), isFalse);
      expect(UpdateChecker.isNewerVersion('v2.8.2-beta.1', '2.8.1'), isTrue);
      expect(UpdateChecker.isNewerVersion('release', '0.0.0'), isFalse);
    });

    test('reads a version with or without its v, in either case', () {
      expect(UpdateChecker.isNewerVersion('V2.9.0', '2.8.1'), isTrue);
      expect(UpdateChecker.isNewerVersion('2.9.0', 'v2.8.1'), isTrue);
      expect(UpdateChecker.isNewerVersion('v2.8.1', 'V2.9.0'), isFalse);
      expect(UpdateChecker.isNewerVersion('2.10.0', '2.9.9'), isTrue,
          reason: 'segments compare as numbers');
    });
  });
}

class _ClosingClient extends http.BaseClient {
  bool closed = false;

  @override
  Future<http.StreamedResponse> send(http.BaseRequest request) async =>
      http.StreamedResponse(
          Stream<List<int>>.value('{"tag_name":"v2.9.0"}'.codeUnits), 200);

  @override
  void close() => closed = true;
}
