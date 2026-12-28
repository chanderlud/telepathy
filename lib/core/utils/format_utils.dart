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

String formatFileSize(int bytes) =>
    bytes < 1000 ? '$bytes bytes' : formatBandwidth(bytes);

String roundToTotalDigits(double number) {
  int integerDigits = number.abs().toInt().toString().length;

  int fractionalDigits = 3 - integerDigits;
  if (fractionalDigits < 0) {
    fractionalDigits = 0;
  }

  return number.toStringAsFixed(fractionalDigits).padRight(4, '0');
}

String truncatePeerId(String peerId) {
  if (peerId.length <= 16) return peerId;
  return '${peerId.substring(0, 8)}…${peerId.substring(peerId.length - 6)}';
}
