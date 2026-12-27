import 'package:process_run/process_run.dart';

class TelepathyShellRunner {
  final Shell _shell = Shell();

  Future<void> run(String command) async {
    await _shell.run(command);
  }

  /// Runs without shell parsing, so that a value a peer can influence, such as
  /// a saved attachment path, cannot add a command.
  Future<void> runArguments(String executable, List<String> arguments) async {
    await _shell.runExecutableArguments(executable, arguments);
  }
}
