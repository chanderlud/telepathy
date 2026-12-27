import 'dart:async';
import 'package:flutter/foundation.dart' show kIsWeb, listEquals;
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/ui/ui.dart';

class NetworkSettingsSection extends StatefulWidget {
  final BoxConstraints constraints;

  const NetworkSettingsSection({super.key, required this.constraints});

  @override
  NetworkSettingsSectionState createState() => NetworkSettingsSectionState();
}

class NetworkSettingsSectionState extends State<NetworkSettingsSection> {
  /// The settings in use, which the form is compared with.
  late NetworkSettings _saved;
  bool unsavedChanges = false;
  bool _saveSucceeded = false;
  bool _isSaving = false;

  final TextEditingController _listenPortInput = TextEditingController();
  final TextEditingController _bindAddressesInput = TextEditingController();

  bool _useCustomRelays = false;
  final TextEditingController _relaysInput = TextEditingController();

  bool _useCustomDns = false;
  final TextEditingController _dnsEndpointInput = TextEditingController();
  final TextEditingController _dnsOriginDomainInput = TextEditingController();

  bool _useCustomPkarr = false;
  final TextEditingController _pkarrRelayInput = TextEditingController();

  /// What is wrong with the input, shown under each field.
  _NetworkInputErrors _errors = const _NetworkInputErrors();

  // The last save stored its settings, but the session manager could not
  // connect with them yet.
  bool _savedOffline = false;

  @override
  void initState() {
    super.initState();
    _saved = context.read<NetworkSettingsController>().networkSettings;
    _showSaved();
  }

  /// Fills the form with the settings in use.
  void _showSaved() {
    _listenPortInput.text = _saved.listenPort.toString();
    _bindAddressesInput.text = _saved.bindAddresses.join(', ');
    _useCustomRelays = _saved.relays != null;
    _useCustomDns = _saved.dns != null;
    _useCustomPkarr = _saved.pkarrRelay != null;
    _showSavedRelays();
    _showSavedDns();
    _showSavedPkarr();
  }

  void _showSavedRelays() =>
      _relaysInput.text = _saved.relays?.join('\n') ?? '';

  void _showSavedDns() {
    _dnsEndpointInput.text = _saved.dns?.endpoint ?? '';
    _dnsOriginDomainInput.text = _saved.dns?.originDomain ?? '';
  }

  void _showSavedPkarr() => _pkarrRelayInput.text = _saved.pkarrRelay ?? '';

  @override
  void dispose() {
    _listenPortInput.dispose();
    _bindAddressesInput.dispose();
    _relaysInput.dispose();
    _dnsEndpointInput.dispose();
    _dnsOriginDomainInput.dispose();
    _pkarrRelayInput.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    double width = widget.constraints.maxWidth < 650
        ? widget.constraints.maxWidth
        : (widget.constraints.maxWidth - 20) / 2;

    return Selector<StateController, bool>(
      selector: (context, controller) => controller.blockAudioChanges,
      builder: (BuildContext context, bool isAudioBusy, _) {
        // blockAudioChanges covers both an active call and an in-progress
        // audio test. Saving network settings requires restarting the
        // session manager, which is only safe when the audio path is idle
        // -- an audio test would otherwise be torn down mid-run, and an
        // active call would be dropped. The previous selector checked
        // isCallActive only, which let the form save during an audio test.
        // A finished save fills the form with what it saved, so nothing can be
        // typed while it runs.
        final bool isLocked = isAudioBusy || _isSaving;
        return Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            if (isAudioBusy)
              _buildWarning(
                  'Network settings cannot be changed during an active call or audio test.'),
            if (_savedOffline)
              Selector<StateController, bool>(
                selector: (context, controller) =>
                    controller.sessionManagerState == ManagerState.active,
                builder: (context, online, _) => online
                    ? const SizedBox.shrink()
                    : _buildWarning(
                        'Settings saved. Telepathy is offline and keeps trying to connect with them.'),
              ),
            // An error that no single field is to blame for.
            if (_errors.backend != null)
              Padding(
                padding: const EdgeInsets.only(bottom: 24),
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    TpIcon(TpIcons.errorCircle,
                        color: context.tp.colors.danger),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(
                        'Backend error: ${_errors.backend}',
                        style: TextStyle(
                          color: context.tp.colors.dangerText,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                    ),
                  ],
                ),
              ),
            if (!kIsWeb) ...[
              Center(
                child: Wrap(
                  spacing: 20,
                  runSpacing: 20,
                  children: [
                    SizedBox(
                        width: width,
                        child: TpTextField(
                          label: 'Bind Addresses',
                          hint: '0.0.0.0, ::, 127.0.0.1',
                          controller: _bindAddressesInput,
                          enabled: !isLocked,
                          onChanged: (_) => _updateUnsavedChanges(),
                          errorText: _errors.bindAddresses,
                        )),
                    SizedBox(
                        width: width,
                        child: TpTextField(
                          label: 'Listen Port',
                          controller: _listenPortInput,
                          enabled: !isLocked,
                          onChanged: (_) => _updateUnsavedChanges(),
                          errorText: _errors.listenPort,
                        )),
                  ],
                ),
              ),
              const SizedBox(height: 8),
            ],
            _buildRelaysSection(isLocked),
            const SizedBox(height: 8),
            if (!kIsWeb) _buildDnsSection(width, isLocked),
            if (!kIsWeb) const SizedBox(height: 8),
            _buildPkarrSection(width, isLocked),
            if (unsavedChanges || _saveSucceeded) const SizedBox(height: 20),
            if (unsavedChanges)
              TpButton(
                label: 'Save Changes',
                onPressed: isLocked ? null : saveChanges,
                width: 100,
              )
            else if (_saveSucceeded)
              Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  TpIcon(TpIcons.checkCircle, color: context.tp.colors.success),
                  const SizedBox(width: 8),
                  Text(
                    'Settings saved',
                    style: TextStyle(
                      color: context.tp.colors.success,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                ],
              ),
          ],
        );
      },
    );
  }

  Widget _buildWarning(String message) {
    return Padding(
      padding: const EdgeInsets.only(bottom: 24),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          TpIcon(TpIcons.warning, color: context.tp.colors.warning),
          const SizedBox(width: 8),
          Expanded(
            child: Text(
              message,
              style: TextStyle(
                color: context.tp.colors.warningText,
                fontWeight: FontWeight.w600,
              ),
            ),
          ),
        ],
      ),
    );
  }

  // The relay URLs input is a multi-line textarea, so it intentionally
  // spans the full available width rather than the half-width `width`
  // used by the single-line DNS and Pkarr inputs below.
  Widget _buildRelaysSection(bool isLocked) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        Row(
          mainAxisAlignment: MainAxisAlignment.spaceBetween,
          children: [
            const Text('Use Custom Relays',
                style: TextStyle(fontWeight: FontWeight.w600)),
            TpSwitch(
              value: _useCustomRelays,
              semanticLabel: 'Use Custom Relays',
              onChanged: isLocked
                  ? null
                  : (value) {
                      // A section that is switched back on shows what was saved.
                      setState(() {
                        _useCustomRelays = value;
                        _showSavedRelays();
                        _errors = const _NetworkInputErrors();
                      });
                      _updateUnsavedChanges();
                    },
            ),
          ],
        ),
        if (_useCustomRelays) ...[
          const SizedBox(height: 10),
          SizedBox(
            width: widget.constraints.maxWidth,
            child: TpTextField(
              label: 'Relay URLs',
              hint: 'https://relay.example.com\nhttps://relay2.example.com',
              controller: _relaysInput,
              maxLines: 4,
              enabled: !isLocked,
              onChanged: (_) => _updateUnsavedChanges(),
              errorText: _errors.relays,
            ),
          ),
        ],
      ],
    );
  }

  Widget _buildDnsSection(double width, bool isLocked) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        Row(
          mainAxisAlignment: MainAxisAlignment.spaceBetween,
          children: [
            const Text('Use Custom DNS',
                style: TextStyle(fontWeight: FontWeight.w600)),
            TpSwitch(
              value: _useCustomDns,
              semanticLabel: 'Use Custom DNS',
              onChanged: isLocked
                  ? null
                  : (value) {
                      // A section that is switched back on shows what was saved.
                      setState(() {
                        _useCustomDns = value;
                        _showSavedDns();
                        _errors = const _NetworkInputErrors();
                      });
                      _updateUnsavedChanges();
                    },
            ),
          ],
        ),
        if (_useCustomDns) ...[
          const SizedBox(height: 10),
          Wrap(
            spacing: 20,
            runSpacing: 20,
            children: [
              SizedBox(
                width: width,
                child: TpTextField(
                  label: 'DNS Endpoint',
                  hint: '127.0.0.1:5353',
                  controller: _dnsEndpointInput,
                  enabled: !isLocked,
                  onChanged: (_) => _updateUnsavedChanges(),
                  errorText: _errors.dnsEndpoint,
                ),
              ),
              SizedBox(
                width: width,
                child: TpTextField(
                  label: 'DNS Origin Domain',
                  hint: '_iroh.example.com.',
                  controller: _dnsOriginDomainInput,
                  enabled: !isLocked,
                  onChanged: (_) => _updateUnsavedChanges(),
                  errorText: _errors.dnsOriginDomain,
                ),
              ),
            ],
          ),
        ],
      ],
    );
  }

  Widget _buildPkarrSection(double width, bool isLocked) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        Row(
          mainAxisAlignment: MainAxisAlignment.spaceBetween,
          children: [
            const Text('Use Custom Pkarr Relay',
                style: TextStyle(fontWeight: FontWeight.w600)),
            TpSwitch(
              value: _useCustomPkarr,
              semanticLabel: 'Use Custom Pkarr Relay',
              onChanged: isLocked
                  ? null
                  : (value) {
                      // A section that is switched back on shows what was saved.
                      setState(() {
                        _useCustomPkarr = value;
                        _showSavedPkarr();
                        _errors = const _NetworkInputErrors();
                      });
                      _updateUnsavedChanges();
                    },
            ),
          ],
        ),
        if (_useCustomPkarr) ...[
          const SizedBox(height: 10),
          SizedBox(
            width: width,
            child: TpTextField(
              label: 'Pkarr Relay',
              hint: 'https://pkarr.example.com',
              controller: _pkarrRelayInput,
              enabled: !isLocked,
              onChanged: (_) => _updateUnsavedChanges(),
              errorText: _errors.pkarrRelay,
            ),
          ),
        ],
      ],
    );
  }

  List<String> _parts(String text, String separator) => text
      .split(separator)
      .map((String part) => part.trim())
      .where((String part) => part.isNotEmpty)
      .toList();

  /// What the form holds. A listen port that is not a number is null.
  ({int? listenPort, List<String> bindAddresses, NetworkSettings settings})
      _entered() {
    final int? listenPort = int.tryParse(_listenPortInput.text.trim());
    final List<String> bindAddresses = _parts(_bindAddressesInput.text, ',');
    return (
      listenPort: listenPort,
      bindAddresses: bindAddresses,
      settings: NetworkSettings(
        listenPort: listenPort ?? _saved.listenPort,
        bindAddresses: bindAddresses,
        relays: _useCustomRelays ? _parts(_relaysInput.text, '\n') : null,
        dns: _useCustomDns
            ? DnsSettings(
                endpoint: _dnsEndpointInput.text.trim(),
                originDomain: _dnsOriginDomainInput.text.trim(),
              )
            : null,
        pkarrRelay: _useCustomPkarr ? _pkarrRelayInput.text.trim() : null,
      ),
    );
  }

  bool _differsFromSaved(NetworkSettings settings) =>
      settings.listenPort != _saved.listenPort ||
      !listEquals(settings.bindAddresses, _saved.bindAddresses) ||
      !listEquals(settings.relays, _saved.relays) ||
      settings.dns != _saved.dns ||
      settings.pkarrRelay != _saved.pkarrRelay;

  String? _validateRelayUrls(List<String> urls) {
    // No relays at all would leave the app without the default ones.
    if (urls.isEmpty) return 'Enter at least one relay URL';
    for (final String url in urls) {
      final Uri? uri = Uri.tryParse(url);
      if (uri == null) {
        return 'Invalid URL: $url';
      }
      if (uri.scheme != 'http' && uri.scheme != 'https') {
        return 'URL must use http or https: $url';
      }
      if (uri.host.isEmpty) {
        return 'URL is missing a host: $url';
      }
    }
    return null;
  }

  String? _validateDnsEndpoint(String text) {
    if (text.isEmpty) {
      return 'DNS endpoint is required';
    }
    final int lastColon = text.lastIndexOf(':');
    if (lastColon <= 0 || lastColon == text.length - 1) {
      return 'DNS endpoint must be host:port';
    }
    final String host = text.substring(0, lastColon);
    final String portText = text.substring(lastColon + 1);
    if (host.isEmpty) {
      return 'DNS endpoint host is required';
    }
    final int? port = int.tryParse(portText);
    if (port == null) {
      return 'DNS endpoint port must be a number';
    }
    if (port < 0 || port > 65535) {
      return 'DNS endpoint port must be between 0 and 65535';
    }
    return null;
  }

  String? _validateDnsOriginDomain(String text) {
    if (text.isEmpty) {
      return 'DNS origin domain is required';
    }
    if (!text.endsWith('.')) {
      return 'DNS origin domain must end with a dot';
    }
    return null;
  }

  String? _validatePkarrUrl(String text) {
    if (text.isEmpty) {
      return 'Pkarr relay is required';
    }
    final Uri? uri = Uri.tryParse(text);
    if (uri == null) {
      return 'Invalid URL';
    }
    if (uri.scheme != 'http' && uri.scheme != 'https') {
      return 'URL must use http or https';
    }
    if (uri.host.isEmpty) {
      return 'URL is missing a host';
    }
    return null;
  }

  void _updateUnsavedChanges() {
    final entered = _entered();
    setState(() {
      unsavedChanges =
          entered.listenPort == null || _differsFromSaved(entered.settings);
    });
  }

  /// What the form can tell is wrong before the backend is asked.
  _NetworkInputErrors _validate() {
    final entered = _entered();
    final NetworkSettings settings = entered.settings;
    final int? listenPort = entered.listenPort;
    final List<String>? relays = settings.relays;
    final DnsSettings? dns = settings.dns;
    final String? pkarrRelay = settings.pkarrRelay;
    return _NetworkInputErrors(
      listenPort: listenPort == null
          ? 'Listen port must be a number'
          : listenPort < 0 || listenPort > 65535
              ? 'Listen port must be between 0 and 65535'
              : null,
      bindAddresses: settings.bindAddresses.isEmpty
          ? 'Enter at least one bind address'
          : null,
      relays: relays == null ? null : _validateRelayUrls(relays),
      dnsEndpoint: dns == null ? null : _validateDnsEndpoint(dns.endpoint),
      dnsOriginDomain:
          dns == null ? null : _validateDnsOriginDomain(dns.originDomain),
      pkarrRelay: pkarrRelay == null ? null : _validatePkarrUrl(pkarrRelay),
    );
  }

  Future<void> saveChanges() async {
    if (_isSaving) return;
    // The backend restarts its session manager for new settings, which a call
    // and an audio test do not allow.
    if (context.read<StateController>().blockAudioChanges) return;

    final _NetworkInputErrors errors = _validate();
    if (errors.any) {
      setState(() {
        _errors = errors;
        unsavedChanges = true;
      });
      return;
    }
    final NetworkSettings settings = _entered().settings;
    if (!_differsFromSaved(settings)) {
      setState(() {
        _errors = const _NetworkInputErrors();
        unsavedChanges = false;
      });
      return;
    }

    setState(() => _isSaving = true);
    final AppliedNetworkSettings applied;
    try {
      applied = await context
          .read<NetworkSettingsController>()
          .applyNetworkSettings(settings, telepathy: context.read<Telepathy>());
    } on NetworkSettingsError catch (error) {
      _keepUnsaved(_NetworkInputErrors.from(error));
      return;
    } catch (error) {
      _keepUnsaved(_NetworkInputErrors(
          backend: 'Failed to save or apply network settings: $error'));
      return;
    }

    if (!mounted) return;
    final bool offline = applied.connectionError != null;
    setState(() {
      _isSaving = false;
      _saved = applied.settings;
      _showSaved();
      _errors = const _NetworkInputErrors();
      unsavedChanges = false;
      // TODO session manager restart is slow so save succeeded takes a while to show up
      _saveSucceeded = !offline;
      _savedOffline = offline;
    });
    Future.delayed(const Duration(seconds: 2), () {
      if (mounted) {
        setState(() => _saveSucceeded = false);
      }
    });
  }

  /// Shows why a save failed. Nothing changed, so what the user typed can be
  /// saved again.
  void _keepUnsaved(_NetworkInputErrors errors) {
    if (!mounted) return;
    setState(() {
      _isSaving = false;
      _errors = errors;
      unsavedChanges = true;
      _saveSucceeded = false;
    });
  }
}

/// The error under each field of the form, and one for the save as a whole.
class _NetworkInputErrors {
  const _NetworkInputErrors({
    this.listenPort,
    this.bindAddresses,
    this.relays,
    this.dnsEndpoint,
    this.dnsOriginDomain,
    this.pkarrRelay,
    this.backend,
  });

  /// Puts what the backend refused under the field it names.
  factory _NetworkInputErrors.from(NetworkSettingsError error) =>
      switch (error.field) {
        NetworkSettingsField.bindAddresses =>
          _NetworkInputErrors(bindAddresses: error.message),
        NetworkSettingsField.relays =>
          _NetworkInputErrors(relays: error.message),
        NetworkSettingsField.dnsEndpoint =>
          _NetworkInputErrors(dnsEndpoint: error.message),
        NetworkSettingsField.pkarrRelay =>
          _NetworkInputErrors(pkarrRelay: error.message),
        null => _NetworkInputErrors(
            backend:
                'Failed to save or apply network settings: ${error.message}'),
      };

  final String? listenPort;
  final String? bindAddresses;
  final String? relays;
  final String? dnsEndpoint;
  final String? dnsOriginDomain;
  final String? pkarrRelay;
  final String? backend;

  bool get any =>
      listenPort != null ||
      bindAddresses != null ||
      relays != null ||
      dnsEndpoint != null ||
      dnsOriginDomain != null ||
      pkarrRelay != null ||
      backend != null;
}
