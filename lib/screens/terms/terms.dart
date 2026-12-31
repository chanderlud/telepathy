import 'dart:convert';

import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/core/logging/console.dart';

enum TermsStatus { missing, changed, privacyChanged, current }

class Terms {
  const Terms(this.options);

  final SharedPreferencesAsync options;

  // Only material changes require a new agreement.
  static const version = '2026-12-27';
  static const privacyVersion = '2026-12-27';

  Future<TermsStatus> status() async {
    try {
      final record = await options.getString('termsAcceptance');
      if (record == null) return TermsStatus.missing;
      if (jsonDecode(record)
          case {
            'version': String accepted,
            'acceptedAt': String date,
          }) {
        if (DateTime.tryParse(date)?.toUtc().toIso8601String() != date) {
          return TermsStatus.missing;
        }
        if (accepted != version) return TermsStatus.changed;
        return await _checkPrivacyNotice();
      }
    } catch (error) {
      DebugConsole.warn('Could not read terms acceptance: $error');
    }
    return TermsStatus.missing;
  }

  Future<TermsStatus> _checkPrivacyNotice() async {
    try {
      if (await options.getString('privacyNotice') == privacyVersion) {
        return TermsStatus.current;
      }
    } catch (error) {
      DebugConsole.warn('Could not read privacy notice status: $error');
    }
    return TermsStatus.privacyChanged;
  }

  Future<void> accept() async {
    await markPrivacySeen();
    await options.setString(
        'termsAcceptance',
        jsonEncode({
          'version': version,
          'acceptedAt': DateTime.now().toUtc().toIso8601String(),
        }));
  }

  Future<void> markPrivacySeen() =>
      options.setString('privacyNotice', privacyVersion);
}
