import 'package:telepathy/core/logging/console.dart';

class TelepathyShellRunner {
  Future<void> run(String command) async {
    DebugConsole.warn('Shell commands are not supported on web');
  }

  Future<void> runArguments(String executable, List<String> arguments) async {
    DebugConsole.warn('Shell commands are not supported on web');
  }
}
