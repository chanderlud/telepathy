# Privacy Policy

**Effective December 27, 2026**

Telepathy is an app for calling, messaging and sharing files directly with people you choose. It is made by Chander Luderman Miller, an independent developer in the United States ("we" in this policy).

This policy covers the Telepathy apps we publish, the web app at [app.telepathy.nexus](https://app.telepathy.nexus/) and the website at [telepathy.nexus](https://telepathy.nexus/). It describes the versions after 2.10.0. Version 2.10.0 and earlier [work differently in a few ways](#older-versions), and so may someone else's copy of Telepathy.

## The short version

- You don't need an account, real name, email address or phone number.
- Calls, messages, files and screen sharing are end-to-end encrypted. We can't see or hear them.
- Your profile, contacts and Rooms are stored on your device. We don't back them up.
- While Telepathy is running, it publishes your Peer ID and the relay you use, so your contacts can find you. Your Peer ID is the code that identifies your profile.
- In the installed apps, your contacts and people in your Rooms may learn your IP address, even before a call.
- We don't sell data or show ads. The installed apps have no analytics.

## What other people can see

People in a call can hear you. In a one-to-one call they also receive the messages and files you send, and your screen if you share it. They can record it, save it or pass it on, and we can't undo that.

**Your IP address.** When you open Telepathy, it tries to reach your contacts to show who is online. When you join a Room, it tries to reach the other members. The installed apps try to connect directly, so these people may learn your IP address even if nobody calls or the call ends up using a relay. An IP address can suggest your internet provider and rough location. The web app always reaches people through a relay.

**Your Peer ID.** Anyone who has it can check whether you have been online recently and which relay you use. The relay is usually near you, so it hints at which part of the world you are in. Share your Peer ID only with people you trust.

**Room details.** Copying a Room's details copies its name and every member's Peer ID. Anyone you send them to can save or forward the list.

**Your ringtone.** If you choose a custom ringtone, Telepathy sends it to the people you call, before they answer, and to the members of a Room when you join.

## Services Telepathy uses

Telepathy needs some outside services to connect people. They can't read your calls, messages or files.

| Service | Why | What it can see |
| --- | --- | --- |
| Discovery, run by n0 unless you choose another | Lets your contacts find your device | Your Peer ID, your relay, your IP address, and the Peer IDs you look up |
| Relays, run by n0 unless you or someone you connect to chose another | Help devices connect, and carry encrypted data when a direct connection isn't possible | IP addresses, which Peer IDs are connected, when, and how much data they send |
| DNS providers | Find the addresses of services | Server names and your IP address or your provider's |
| GitHub | Tells the installed apps whether a new version is out | Your IP address, the time, and that the request comes from Telepathy |
| Cloudflare | Hosts our website and web app, and counts visits | Your IP address, the pages you open, the page that sent you, how fast pages load, your browser, operating system, device type and approximate country |

**Discovery.** Telepathy refreshes your published record about every five minutes while it is running. It looks up the Peer IDs of your contacts and Room members when it needs to reach them. The IDs and their timing can suggest who you know.

Telepathy uses encrypted connections to discovery servers and relays on the internet, and never sends Peer IDs through DNS. If you or a contact uses an HTTP server on a private network, others on that network may see Peer IDs.

**DNS.** Telepathy uses DNS to find servers by name. These requests may go to your network's provider or a public one such as Cloudflare, Google or Quad9. Your network may see the names.

**n0** makes iroh, the networking software in Telepathy, and runs free public servers for it. n0 explains [what its relays can see](https://docs.iroh.computer/concepts/security-privacy). It says it watches its public relays for abuse and gives no guarantees about privacy or uptime. We don't know how long n0 keeps connection records. You can [choose other discovery and relay servers](https://telepathy.nexus/docs/self-hosting).

**GitHub** is contacted each time an installed app starts, unless you turn this off, and when you select **Check for updates**. The request doesn't include your Peer ID. You can turn off the automatic check in **Settings → General → Check for updates on launch**. The web app doesn't make this request.

**Cloudflare Web Analytics** runs only on our website and web app. Cloudflare says it doesn't use cookies or fingerprint visitors to count visits.

[GitHub](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement), [Cloudflare](https://www.cloudflare.com/privacypolicy/) and [Google](https://policies.google.com/privacy) have their own privacy policies. These services may handle data in the United States and other countries.

## What stays on your device

| Data | Where it is | How long it stays |
| --- | --- | --- |
| Your private key, nickname, contacts and Rooms | Your device's secure storage, or your browser's storage for the web app | Until you delete the profile. Uninstalling the app may leave it behind. Clearing a browser's site data removes it |
| Messages | Memory only | Until the call ends |
| Files you receive but haven't saved | Memory only | Until you save or discard them, or close Telepathy |
| Files you save | A Telepathy folder in Downloads on a computer, the app's own storage on a phone or tablet, or your browser's downloads | Until you delete them. On a phone or tablet, deleting the app also deletes them. On Android, so does clearing the app's data |
| Settings and your custom ringtone | App storage | Until you change them or clear the app's data |
| Logs | Memory. Computers may also save log files | Up to seven daily files are kept as new ones are written. Older files can stay until you delete them |

**Received files.** Telepathy asks before it saves a file that someone sends you in a one-to-one call. Until then it keeps the file in memory, up to a limit, and may show a preview of an image. The installed apps list your files in **Settings → Received Files**, where you can save, open or delete them. The web app lists only the files you saved since you opened it, and keeps that list in memory. On a phone or tablet you can also share a file or save a copy somewhere else. The app or service you choose then handles that copy under its own policy. We don't check files for harmful content, so open them only if you trust the sender. On Android 9 and earlier, other apps with permission to read storage may be able to read these files.

**Logs** can include Peer IDs, IP addresses and error details. If your saved private key is damaged, an error can include it. We never receive logs unless you send them to us, so check them first.

If your device can't use its secure storage, Telepathy starts with a temporary profile and tells you. Changes to it are lost when you quit.

Your device's own backup may copy some of this data, including received files.

## Permissions

- **Microphone:** for calls, Rooms and the Sound Test. On a phone or tablet, a call or Room keeps using the microphone when you open another app or lock the screen, until you hang up or the call ends.
- **Notifications (Android):** to show a notification while you are in a call or Room, with a button to hang up. Calls work if you say no. Telepathy then shows no notification, and you hang up in the app.
- **Local network:** to connect to people on the same network, and to ask your router for a direct connection.
- **Files:** only the ones you choose or paste. Telepathy also saves the files you accept.
- **Screen:** only when you share it, which works on Windows. Sharing can show everything on that screen, including notifications.

You can change permissions in your device's or browser's settings.

## When you contact us

If you email us, Cloudflare passes the message to our email provider. We use your address and what you wrote to reply, to look into abuse and to fix problems. Don't send us private keys or sexual images. Bug reports you post on GitHub are public.

**If someone reports you,** we may receive your Peer ID and what they say happened. We use it to look into the report and protect people. You can ask us about it, but we may need to protect the person who wrote to us.

**How long we keep it.** We delete abuse reports within two years of the last message about them, and other email within one year of the last message. We keep something longer only if the law requires it or a legal case is still open.

**Who we share it with.** We promptly report apparent online child sexual abuse or exploitation to the NCMEC CyberTipline when the law requires it. NCMEC is the US center for missing and exploited children, and it can share reports with the police. We may also report other concerns about a child's safety. For other abuse, we may share the details needed with the police, a child-protection organization or a network operator, to protect someone or follow the law.

## Deleting your data

To delete a profile, end your call and go to **Settings → Profiles → Delete Profile**. This removes the profile and erases its private key, nickname, contacts and Rooms from your device. If erasing fails, open Telepathy again so it can retry. If you delete the profile you are using, Telepathy switches to another one first, or creates a new, empty one with a new Peer ID.

Deleting a profile leaves saved files, settings, your ringtone, logs and backups in place. The [data guide](https://telepathy.nexus/guides/your-data) explains how to remove what is on your device. Manage backups in your device's settings.

Your old published record stops being refreshed when you switch profiles or quit Telepathy. It may stay visible for a while, and we can't remove it. We also can't remove copies other people saved or records that independent services keep.

## Your rights

Depending on where you live, you may have the right to see, correct or delete personal data about you, to limit how it is used, or to get a copy you can take to another service. Email [chander@telepathy.nexus](mailto:chander@telepathy.nexus) to ask. We'll normally answer within one month. If the law allows more time and we need it, we'll tell you why within that month.

**You can object** to any use based on our legitimate interests, listed below, by emailing the same address.

If you are in the European Economic Area, the United Kingdom or Switzerland, we rely on these legal grounds:

- **Providing the service you asked for:** discovery, relays and DNS.
- **Our legitimate interests:** checking for updates so people run a safe version, counting website visits so we know the site works, answering email, and handling abuse reports to protect people.
- **Legal duties:** keeping or sharing something the law requires.

If you think we handled your data wrongly, email us. We'll look into it and tell you the outcome. You can also complain to your local data protection authority. In the United Kingdom, that is the Information Commissioner's Office.

## Children

Telepathy is for people aged 13 or older. If the law where you live sets a higher age, that age applies. If you think we have personal data from a younger child, email us. We'll delete it unless we need to keep it to protect someone or follow the law. Children can always ask us for help.

## Security

Encryption protects what you send while it travels. It doesn't protect you from a stolen or infected device, or from someone pretending to be a person you know. Check a new contact's Peer ID with them in another way before you trust it.

To report a security problem, follow the [security policy](https://github.com/chanderlud/telepathy/blob/master/SECURITY.md).

## Older versions

In version 2.11.0 and earlier, Telepathy saves the files people send you without asking and doesn't list them. The installed apps look up Peer IDs through DNS, partly unencrypted. After an update, Telepathy uses n0's servers instead of your own DNS server or public HTTP servers, unless you enter HTTPS addresses.

In version 2.10.0 and earlier:

- Someone who has your Peer ID may be able to learn your IP address by trying to connect, even if you never added them. This doesn't affect the web app.
- Files people send you are saved without a limit.
- Log files on a computer stay until you delete them.
- The web app also asks GitHub whether a new version is out. It loads fonts for emoji and some alphabets from Google, which can see your IP address, that you use Telepathy and which fonts you need.

Update Telepathy to change this. We update the web app for you.

## Changes

We'll post changes here and update the date at the top. Before we change how we use your data, we'll explain it on [telepathy.nexus](https://telepathy.nexus/) and in the next version of the app, and ask for your permission if the law requires it.

## Contact

- Privacy: [chander@telepathy.nexus](mailto:chander@telepathy.nexus)
- Abuse: [abuse@telepathy.nexus](mailto:abuse@telepathy.nexus)
