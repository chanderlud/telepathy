import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/utils/format_utils.dart';

void main() {
  test('a call time reads as hours, minutes and seconds', () {
    expect(formatTime(0), '00:00:00');
    expect(formatTime(999), '00:00:00');
    expect(formatTime(1000), '00:00:01');
    expect(formatTime(59999), '00:00:59');
    expect(formatTime(60000), '00:01:00');
    expect(formatTime(3599999), '00:59:59');
    expect(formatTime(3600000), '01:00:00');
    expect(formatTime(3 * 3600000 + 25 * 60000 + 9000), '03:25:09');
    expect(formatTime(100 * 3600000 + 5 * 60000 + 7000), '100:05:07',
        reason: 'a call can run for days');
  });

  test('bandwidth is shown in the unit that fits it', () {
    expect(formatBandwidth(null), '?');
    expect(formatBandwidth(0), '0.00 KB');
    expect(formatBandwidth(1500), '1.50 KB');
    expect(formatBandwidth(12340), '12.3 KB');
    expect(formatBandwidth(99900), '99.9 KB');
    expect(formatBandwidth(100000), '0.10 MB');
    expect(formatBandwidth(2500000), '2.50 MB');
    expect(formatBandwidth(99900000), '99.9 MB');
    expect(formatBandwidth(100000000), '0.10 GB');
    expect(formatBandwidth(42000000000), '42.0 GB');
  });

  test('a number is rounded to three digits', () {
    expect(roundToTotalDigits(0), '0.00');
    expect(roundToTotalDigits(1.234), '1.23');
    expect(roundToTotalDigits(9.5), '9.50');
    expect(roundToTotalDigits(12.34), '12.3');
    expect(roundToTotalDigits(-1.234), '-1.23');
    expect(roundToTotalDigits(-12.34), '-12.3');
  });

  test('a number that rounds up to one more digit still has three', () {
    expect(roundToTotalDigits(9.994), '9.99');
    expect(roundToTotalDigits(9.996), '10.0');
    expect(roundToTotalDigits(99.94), '99.9');
    expect(roundToTotalDigits(99.96), '100');
    expect(roundToTotalDigits(-9.996), '-10.0');
    expect(formatBandwidth(99999), '100 KB');
    expect(formatBandwidth(99999999), '100 MB');
  });

  test('a number with three digits or more keeps its size', () {
    expect(roundToTotalDigits(123.4), '123');
    expect(roundToTotalDigits(999), '999');
    expect(roundToTotalDigits(1234.5), '1235');
    expect(formatBandwidth(250000000000), '250 GB');
  });
}
