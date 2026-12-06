import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:telepathy/core/rust/types.dart';

const String postQuantumIcon = 'assets/icons/ShieldYes.svg';
const String classicalIcon = 'assets/icons/ShieldAlert.svg';
const String refusedIcon = 'assets/icons/ShieldX.svg';

/// Readable name of a TLS key exchange group as reported by the core (IANA spelling).
String keyExchangeLabel(String group) => switch (group) {
      'X25519MLKEM768' => 'X25519 + ML-KEM-768',
      'secp256r1MLKEM768' => 'P-256 + ML-KEM-768',
      'MLKEM512' => 'ML-KEM-512',
      'MLKEM768' => 'ML-KEM-768',
      'MLKEM1024' => 'ML-KEM-1024',
      'secp256r1' => 'P-256',
      'secp384r1' => 'P-384',
      _ => group,
    };

/// Whether the group combines ML-KEM with a classical curve.
bool isHybridKeyExchange(String group) =>
    group == 'X25519MLKEM768' || group == 'secp256r1MLKEM768';

/// Readable name of a TLS 1.3 cipher suite.
String cipherSuiteLabel(String suite) => switch (suite) {
      'TLS13_AES_256_GCM_SHA384' => 'AES-256-GCM',
      'TLS13_AES_128_GCM_SHA256' => 'AES-128-GCM',
      'TLS13_CHACHA20_POLY1305_SHA256' => 'ChaCha20-Poly1305',
      _ => suite,
    };

/// Explains a refused session to the user; [name] is the contact's nickname.
String refusalExplanation(SessionRefusal refusal, String name) =>
    switch (refusal) {
      SessionRefusal_NotPostQuantum(:final keyExchange) =>
        "$name's app only offered ${keyExchangeLabel(keyExchange)}, and your settings "
            "require post-quantum key exchange. They're probably using the web app.",
      SessionRefusal_PeerRequiresPostQuantum() => kIsWeb
          ? '$name only accepts post-quantum sessions, which the web app can\'t provide yet. '
              'Use the desktop or mobile app to reach them.'
          : '$name only accepts post-quantum sessions, and this connection couldn\'t provide one.',
    };

/// Short label for a refused session.
String refusalLabel(SessionRefusal refusal) => switch (refusal) {
      SessionRefusal_NotPostQuantum() => 'Not post-quantum',
      SessionRefusal_PeerRequiresPostQuantum() => 'Requires post-quantum',
    };

/// Compact duration, e.g. "12 min 48 s".
String formatDuration(int seconds) {
  final int hours = seconds ~/ 3600;
  final int minutes = (seconds % 3600) ~/ 60;
  final int rest = seconds % 60;
  if (hours > 0) return '$hours h $minutes min';
  if (minutes > 0) return '$minutes min $rest s';
  return '$rest s';
}

/// Bytes in decimal units, e.g. "38.4 KB".
String formatBytes(int bytes) {
  if (bytes < 1000) return '$bytes B';
  if (bytes < 1000000) return '${(bytes / 1000).toStringAsFixed(1)} KB';
  return '${(bytes / 1000000).toStringAsFixed(1)} MB';
}

/// A bit rate, e.g. "8.1 Mb/s".
String formatBitRate(int bitsPerSecond) {
  if (bitsPerSecond < 1000) return '$bitsPerSecond b/s';
  if (bitsPerSecond < 1000000) {
    return '${(bitsPerSecond / 1000).toStringAsFixed(0)} kb/s';
  }
  return '${(bitsPerSecond / 1000000).toStringAsFixed(1)} Mb/s';
}

/// Upload and download rates in one shared unit, e.g. "4.1 / 3.9 KB/s".
String formatRatePair(int upBytesPerSecond, int downBytesPerSecond) {
  final int larger = upBytesPerSecond > downBytesPerSecond
      ? upBytesPerSecond
      : downBytesPerSecond;
  if (larger < 1000) return '$upBytesPerSecond / $downBytesPerSecond B/s';
  final (double divisor, String unit) =
      larger < 1000000 ? (1000.0, 'KB/s') : (1000000.0, 'MB/s');
  return '${(upBytesPerSecond / divisor).toStringAsFixed(1)} / '
      '${(downBytesPerSecond / divisor).toStringAsFixed(1)} $unit';
}

/// Packet loss of [lost] out of [sent], e.g. "0.2%".
String formatLoss(int lost, int sent) {
  if (sent == 0) return '0.0%';
  return '${(lost * 100 / sent).toStringAsFixed(1)}%';
}

/// Shortened peer id for display, e.g. "k5d1…9qfa".
String shortPeerId(String peerId) => peerId.length <= 10
    ? peerId
    : '${peerId.substring(0, 4)}…${peerId.substring(peerId.length - 4)}';
