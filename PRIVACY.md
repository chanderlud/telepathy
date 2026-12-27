# Privacy Policy

**Effective [DATE]**

Telepathy is an app for calling, messaging and sharing files directly with people you choose. It is made by Chander Luderman Miller ("we" in this policy).

This policy covers the Telepathy apps we publish, the web app at [app.telepathy.nexus](https://app.telepathy.nexus/) and the website at [telepathy.nexus](https://telepathy.nexus/). Someone else's copy of Telepathy may work differently.

## The short version

- There is no account. We don't ask for your name, email address or phone number.
- Calls, messages, files and screen sharing are end-to-end encrypted. We can't see or hear them.
- Your profile, contacts and Rooms stay on your device. We have no copy.
- While Telepathy is open, it publishes your Peer ID and the relay you use, so your contacts can find you.
- The people you connect with can usually see your IP address.
- We don't sell data or show ads. The installed apps have no analytics.

## What other people can see

People you call or share a Room with receive what you say, send and share. They can record it, save it or pass it on, and we can't undo that.

They can usually see your IP address too, because Telepathy connects devices directly when it can. An IP address can reveal your internet provider and rough location. A connection can start before anyone answers a call.

If you choose a custom ringtone, Telepathy sends it to the people you call, before they answer.

Your Peer ID is not secret. Anyone who has it can check whether you have been online recently and which relay you use.

## Services Telepathy uses

Telepathy needs some outside services to connect people. They can't read your calls, messages or files.

| Service | Why | What it can see |
| --- | --- | --- |
| Discovery, run by n0 | Lets your contacts find your device | Your Peer ID, your relay, your IP address, and the Peer IDs you look up |
| Relays, run by n0 | Help devices connect, and carry encrypted data when a direct connection isn't possible | IP addresses, which Peer IDs are connected, when, and how much data they send |
| DNS providers | Find the address of a contact or service | The Peer IDs you look up, and your IP address or your provider's |
| GitHub | Tells the installed apps whether a new version is out | Your IP address and the time |
| Cloudflare | Hosts our website and web app, and counts visits | Your IP address, the pages you open, your browser, device type and approximate country |

**Discovery** starts when you open Telepathy, before you make a call. It repeats every few minutes while the app is open. Your contacts are looked up at the same time.

**DNS** lookups usually go to the provider your device or network uses. Telepathy may also use Cloudflare, Google or Quad9. These lookups are not always encrypted.

**n0** is the company behind [iroh](https://docs.iroh.computer/concepts/security-privacy), the networking software in Telepathy. We don't control how long it keeps connection records. You can [use your own discovery and relay servers](https://telepathy.nexus/docs/self-hosting) instead.

**GitHub** is contacted each time an installed app starts. The request doesn't include your Peer ID. You can turn it off in **Settings → General → Check for updates on launch**. The web app doesn't make this request.

**Cloudflare Web Analytics** runs only on our website and web app. Cloudflare says it doesn't use cookies or follow individual visitors.

These companies have their own policies: [n0](https://www.iroh.computer/legal), [GitHub](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement), [Cloudflare](https://www.cloudflare.com/privacypolicy/). They may handle data in the United States and other countries.

## What stays on your device

| Data | Where it is | How long it stays |
| --- | --- | --- |
| Your private key, nickname, contacts and Rooms | Your device's secure storage, or your browser's storage for the web app | Until you delete the profile |
| Messages | Memory only | Until the call ends |
| Files you receive | A Telepathy folder in Downloads on a computer, the app's private storage on a phone, or your browser's downloads | Until you delete them. Android also deletes them when you uninstall the app |
| Settings and your custom ringtone | App storage | Until you change them or clear the app's data |
| Logs | Memory. Computers may also save log files | Log files are replaced after seven days of use |

Files people send you during a call are saved automatically, up to a limit.

Logs can include Peer IDs, IP addresses and error details. We never receive them unless you send them to us, so check them first.

Your device's own backup may copy some of this data.

## Permissions

- **Microphone:** for calls, Rooms and the Sound Test.
- **Local network:** to connect to people on the same network, and to ask your router for a direct connection.
- **Files and screen:** only what you choose to send or share.

## When you contact us

If you email us, we receive your email address and whatever you include. We use it to reply, to look into reports of abuse and to fix problems.

We keep abuse reports for up to two years, and other email for as long as we need it to help you. We keep something longer only if the law requires it. We may share an abuse report with the police, a child-protection organization or a network operator when that is needed to protect someone or follow the law.

## Deleting your data

You can delete a profile in **Settings → Profiles**. This deletes its private key, nickname, contacts and Rooms from your device. It doesn't delete received files, settings, your ringtone, logs or backups. The [data guide](https://telepathy.nexus/guides/your-data) explains how to remove those.

We can't delete what other people saved, or records kept by the services above. Your published Peer ID and relay stop being updated when you close the app or delete the profile.

## Your rights

Depending on where you live, you may have the right to see, correct, delete or receive a copy of personal data about you, or to object to its use. Email [chander@telepathy.nexus](mailto:chander@telepathy.nexus) to ask. For most people, the only data we hold is email they sent us.

We don't sell personal data or share it for advertising.

If you are in the European Economic Area, the United Kingdom or Switzerland, we rely on these legal grounds:

- **Providing the service you asked for:** discovery, relays and DNS.
- **Our legitimate interests:** checking for updates, counting website visits, answering email and handling abuse reports.
- **Legal duties:** keeping or sharing something the law requires.

You can also complain to your local data protection authority.

## Children

Telepathy is not for children under 13, or under the minimum age for online services where you live. We don't knowingly collect their data. If you think a child has sent us personal data, email us and we'll delete it.

## Security

Encryption protects what you send while it travels. It doesn't protect you from a stolen or infected device, or from someone pretending to be a person you know. Check a new contact's Peer ID with them in another way before you trust it.

To report a security problem, follow the [security policy](https://github.com/chanderlud/telepathy/blob/master/SECURITY.md).

## Changes

We'll post changes here and update the date at the top. If a change affects how your data is used, we'll tell you in the app before it applies.

## Contact

- Privacy: [chander@telepathy.nexus](mailto:chander@telepathy.nexus)
- Abuse: [abuse@telepathy.nexus](mailto:abuse@telepathy.nexus)
