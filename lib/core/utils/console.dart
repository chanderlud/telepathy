import 'package:telepathy/core/rust/flutter/logging.dart' show FrontendLogLevel;

Console console = Console();

class DebugConsole {
  /// Also receives warnings and errors, so they reach the trace file.
  static void Function(FrontendLogLevel level, String message)? sink;

  static void log(String message) {
    console.push(message, 'log');
  }

  static void error(String message) {
    console.push(message, 'error');
    sink?.call(FrontendLogLevel.error, message);
  }

  static void warn(String message) {
    console.push(message, 'warning');
    sink?.call(FrontendLogLevel.warning, message);
  }

  static void info(String message) {
    console.push(message, 'info');
  }

  static void debug(String message) {
    console.push(message, 'debug');
  }
}

class Console {
  static const int maxEntries = 1000;

  /// The longest message an entry keeps, in UTF-16 code units.
  static const int maxEntryLength = 4096;

  List<Log> logs = [];

  void push(String message, String type) {
    logs.add(Log(_shorten(message), type, DateTime.now()));
    if (logs.length > maxEntries) logs.removeAt(0);
  }

  static String _shorten(String message) {
    if (message.length <= maxEntryLength) return message;
    // Characters outside the basic plane, such as emoji, take two code units.
    final bool splitsCharacter =
        (message.codeUnitAt(maxEntryLength - 1) & 0xFC00) == 0xD800;
    return message.substring(
        0, splitsCharacter ? maxEntryLength - 1 : maxEntryLength);
  }

  List<Log> getLogs(String? filter) {
    if (filter == null) {
      return logs;
    }

    String lowerFilter = filter.toLowerCase();
    return logs
        .where((log) => log.message.toLowerCase().contains(lowerFilter))
        .toList();
  }
}

class Log {
  String message;
  String type;
  DateTime time;

  Log(this.message, this.type, this.time);
}
