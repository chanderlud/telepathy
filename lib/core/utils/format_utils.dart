import 'dart:math' show pow;

String formatTime(int milliseconds) {
  int seconds = milliseconds ~/ 1000;
  int minutes = seconds ~/ 60;
  int hours = minutes ~/ 60;

  String hoursStr = hours.toString().padLeft(2, '0');
  String minutesStr = (minutes % 60).toString().padLeft(2, '0');
  String secondsStr = (seconds % 60).toString().padLeft(2, '0');

  return '$hoursStr:$minutesStr:$secondsStr';
}

String formatBandwidth(int? bytes) {
  if (bytes == null) {
    return '?';
  } else if (bytes < 100000) {
    return '${roundToTotalDigits(bytes / 1000)} KB';
  } else if (bytes < 100000000) {
    return '${roundToTotalDigits(bytes / 1000000)} MB';
  } else {
    return '${roundToTotalDigits(bytes / 1000000000)} GB';
  }
}

String formatFileSize(int bytes) => switch (bytes) {
      < 1000 => '$bytes bytes',
      < 1000000 => '${(bytes / 1000).round()} KB',
      < 1000000000 => '${(bytes / 1000000).toStringAsFixed(1)} MB',
      _ => '${(bytes / 1000000000).toStringAsFixed(1)} GB',
    };

const List<String> _months = <String>[
  'Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', //
  'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec',
];

/// Such as "28 Dec 2026".
String formatDate(DateTime date) =>
    '${date.day} ${_months[date.month - 1]} ${date.year}';

/// Writes [number] with three digits, or more when its integer part has more.
String roundToTotalDigits(double number) {
  int fractionalDigits = 2;
  // Rounding can add a digit, as from 9.996 to 10.00.
  while (fractionalDigits > 0 &&
      double.parse(number.toStringAsFixed(fractionalDigits)).abs() >=
          pow(10, 3 - fractionalDigits)) {
    fractionalDigits--;
  }

  return number.toStringAsFixed(fractionalDigits);
}

String truncatePeerId(String peerId) {
  if (peerId.length <= 16) return peerId;
  return '${peerId.substring(0, 8)}…${peerId.substring(peerId.length - 6)}';
}
