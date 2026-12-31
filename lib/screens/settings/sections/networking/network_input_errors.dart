import 'package:telepathy/core/types.dart';

/// The error under each field of the form, and one for the save as a whole.
class NetworkInputErrors {
  const NetworkInputErrors({
    this.listenPort,
    this.bindAddresses,
    this.relays,
    this.pkarrRelay,
    this.backend,
  });

  /// Puts what the backend refused under the field it names.
  factory NetworkInputErrors.from(NetworkSettingsError error) =>
      switch (error.field) {
        NetworkSettingsField.bindAddresses =>
          NetworkInputErrors(bindAddresses: error.message),
        NetworkSettingsField.relays =>
          NetworkInputErrors(relays: error.message),
        NetworkSettingsField.pkarrRelay =>
          NetworkInputErrors(pkarrRelay: error.message),
        null => NetworkInputErrors(
            backend:
                'Failed to save or apply network settings: ${error.message}'),
      };

  final String? listenPort;
  final String? bindAddresses;
  final String? relays;
  final String? pkarrRelay;
  final String? backend;

  bool get any =>
      listenPort != null ||
      bindAddresses != null ||
      relays != null ||
      pkarrRelay != null ||
      backend != null;
}

String _serverError(String server) =>
    '$server needs a valid https:// URL. HTTP is only allowed for localhost or a private IP address.';

String? validateRelayUrls(List<String> urls) {
  if (urls.isEmpty) return 'Enter at least one relay URL';
  for (int i = 0; i < urls.length; i++) {
    if (!isAllowedServerUrl(url: urls[i])) {
      return _serverError('Relay ${i + 1}');
    }
  }
  return null;
}

String? validatePkarrUrl(String text) {
  if (text.isEmpty) return 'Pkarr relay is required';
  return isAllowedServerUrl(url: text) ? null : _serverError('The Pkarr relay');
}
