---
name: update-legal-versions
description: Keeps Telepathy’s in-app agreement and notice versions in sync when changing or reviewing the Terms of Service (docs/TERMS.md) or Privacy Policy (PRIVACY.md).
---

# Update legal versions

The website sync publishes the documents, but the app checks the constants in `lib/screens/terms/terms.dart` at launch. Update the relevant constant in the same PR as the document. Use the document’s new **Effective** date in `YYYY-MM-DD` format. The prompt appears when the updated app launches, even if the date is in the future.

| Document change | App change |
| --- | --- |
| Material change to `docs/TERMS.md` | Set `Terms.version` to the new terms date. Explain the change in `lib/screens/terms/terms_gate.dart` before asking returning users to agree again. |
| New version of `PRIVACY.md` | Set `Terms.privacyVersion` to the new policy date. Keep the existing agreement for a privacy-only update. Explain any change in data use in the dismissible notice in `lib/screens/terms/privacy_notice.dart`. |

Apply both rows independently. If both versions change, explain both changes on the agreement screen. Accepting the terms also marks the policy as seen, so users skip the separate notice.

Leave versions alone for typo or formatting fixes. If a new version lacks a distinct effective date, flag it for the maintainer. Reusing the previous date silently skips the prompt.

Check the dates against the documents, then verify the returning-user flow in `test/screens/terms/terms_gate_test.dart` with the Dart checks in `AGENTS.md`.
