/// Darkens a packed ARGB color by [amount] (0 to 1), preserving its alpha.
///
/// Each RGB channel is multiplied by `1 - amount` and truncated to a byte.
int darkenColor(int argb, double amount) {
  assert(amount >= 0 && amount <= 1, '"amount" should be between 0.0 and 1.0');

  final double factor = 1 - amount;
  int scale(int channel) => (channel * factor).clamp(0, 255).toInt();

  final int alpha = (argb >> 24) & 0xFF;
  final int red = scale((argb >> 16) & 0xFF);
  final int green = scale((argb >> 8) & 0xFF);
  final int blue = scale(argb & 0xFF);
  return (alpha << 24) | (red << 16) | (green << 8) | blue;
}
