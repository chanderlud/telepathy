import 'package:process_run/process_run.dart';

class TelepathyShellRunner {
  final Shell _shell = Shell();

  Future<void> run(String command) async {
    await _shell.run(command);
  }

  /// Runs [executable] with [arguments] without shell script parsing.
  ///
  /// Peer-influenced values (e.g. saved attachment paths) must be passed
  /// here so they can never introduce command separators or quotes.
  Future<void> runArguments(String executable, List<String> arguments) async {
    await _shell.runExecutableArguments(executable, arguments);
  }
}
