# Security and privacy

## What we protect

- **Provider credentials.** These are tokens for usage sources. They stay on the owner's computer or the Pi, never on a display, in logs, in Git or in URLs.
- **What the pages show (such as usage figures) and the list of pages.** They are private to the household.
- **Control of the hub.** Only admins connected with a pairing code may add, remove or reorder pages, or add and revoke displays.
- **Honesty of figures.** Nothing invented is ever presented as real usage.

## Threat model

| Threat | In scope | Defence |
|---|---|---|
| Another device on the home Wi-Fi reading figures or changing settings | Yes | Every request is authenticated, with separate admin, display and helper sign-ins. The hub is LAN-only and accepts private source addresses only. |
| A spoofed mDNS answer or a hijacked IP address impersonating the hub | Yes | Discovery is never trust. Clients pin the hub's certificate and key, installed out of band. |
| An unknown or unconnected display | Yes | It has no credential, so it gets nothing. Enrolment needs a short-lived, single-use secret from an admin. |
| A lost or stolen display | Yes | Revoke it in the app. Its token stops working immediately. It never held provider credentials. |
| Stolen app configuration | Yes | The admin token lives in the OS credential store, never a plain file. `hubd admin revoke` and `revoke-all` on the Pi cut it off. |
| A hub, app or network that offers hostile Display firmware (the software inside a display) | Yes | Displays install only packages signed by a key they already hold, for their own board, at or above their security floor; the hub only stores and passes packages on, and never signs. An attempt budget on each display (five downloads, then one per four hours of its own running time) stops a hostile hub wearing out its flash ([firmware-updates.md](firmware-updates.md), "Threat model"). |
| Tampered or unofficial Display firmware in a download | Yes | The official signing keys never reach GitHub or CI. The release builds the Display firmware again and refuses a package that isn't the same byte for byte, or that isn't signed by, and trusting exactly, the official keys. The app ignores a bundled package that fails its checks or isn't signed by a key built into it ([firmware/official/README.md](../firmware/official/README.md)). |
| Malformed or oversized requests and responses | Yes | The token is checked before a body is parsed. Body limits, timeouts, a concurrency cap, strict validation and bounded text. |
| Accidental exposure of keys in logs, Git or fixtures | Yes | Credentials sit in redacting types. Request logs record no headers or queries. A test asserts no token reaches the logs. The Git ignore rules and pre-commit checks cover the rest. |
| Someone with root on the Pi, or an unlocked computer | Partly | Documented below. Out of reach of software alone. |
| Attacks from the internet | Out of scope by design | There is no inbound internet service, no UPnP and no port forwarding. Outbound connections to providers are fine. |

## Rules the code follows

1. Development mode (`hubd dev`) is plain HTTP with no authentication. It refuses every address except loopback, and is never deployable. Tested.
2. No listener on the network until HTTPS and authentication are in place (milestone 2).
3. No `danger_accept_invalid_certs` or equivalent, anywhere.
4. No provider credentials or admin tokens in Display firmware, logs, fixtures, URLs, command-line flags or Git.
5. No browser cookies or session tokens copied from another app, and no undocumented endpoints.
6. A meter item's `percent` (and a big number's `value`) is `null` when unknown, never zero. Every page carries its data quality. Demo figures say so on screen.
7. Text from users and providers is normalised, stripped of control and invisible characters, and bounded before it reaches a display.

## The hub's identity

`hubd` creates an ECDSA P-256 key and a self-signed certificate the first time it starts, in `/var/lib/display-hub/identity/`. The key is mode 0600, in a 0700 folder owned by the service user.

- **How it is protected:**
  - Files are written atomically, so a power cut leaves the old file or the whole new one.
  - The key and certificate are checked against each other at every start.
  - If the database exists but the identity doesn't, `hubd` **refuses to start**. Every display and admin trusts this exact key, so it is never replaced silently.
- **What trusts it:**
  - **The app and the simulator** pin the SHA-256 of its public key (SPKI). A custom rustls verifier accepts that key only, and still checks handshake signatures normally.
  - **Displays** get the full certificate and check the fixed name `hub.display-hub.internal`, which is what ESP-IDF supports.
  - Addresses and `.local` names are only where to look, never proof of identity. A spoofed mDNS answer or a hijacked IP address gets a TLS failure, and nothing is sent. Tested.

## Connecting the desktop app

1. On the Pi, over SSH: `sudo -u display-hub hubd pair-admin`. This prints a pairing code, `dh1.<payload>.<crc>`, holding:
   - the hub's address and port;
   - its key's SHA-256;
   - a 128-bit one-time secret.

   The hub stores only the secret's hash. The secret expires after 10 minutes and works once.
2. Paste the code into the app. The app connects, pins the key from the code, and exchanges the secret for a long-lived admin token (`dha_…`, 256 bits). It keeps the token in the operating system's credential store (Windows Credential Manager, the macOS keychain, or the Secret Service keyring on Linux).
3. **Why this resists a man in the middle:** the key pin travels with the secret, out of band, over SSH. The guarantee is only as good as SSH's own host-key check, so accept the Pi's SSH host key with care the first time.
4. **Code reuse:** a code used a second time is refused, logged as a warning and recorded as an `ALARM_` event in the audit log. It may mean someone else saw the code.
5. **Revoking admins:** `hubd admin list` shows every admin. `hubd admin revoke <id>` and `hubd admin revoke-all` cut them off immediately, for example after losing a computer.

## Enrolling a display

1. In the app, choose **Add a display**. The hub issues a one-time enrolment secret (10 minutes, single use) and returns its certificate.
2. The app builds a provisioning bundle (hub addresses, the certificate and its hash, the secret, and optionally Wi-Fi details) and sends it over USB. A display that is already set up refuses a new bundle until it is factory-reset on the device itself.
3. The display connects over Wi-Fi, checks the certificate and name, and enrols. It receives a revocable device token (`dhd_…`) and keeps it in encrypted flash.
4. **A lost answer:** if the hub's answer never reaches the display, the display tries the same secret again later. For 30 minutes after the first use, and until the display first uses its token, the hub answers such a retry again, but only from the same address and for the same kind of display and hardware, and at most 5 times. Each answer revokes the token before it, so only one ever works. The display keeps its entry in the app. Anything else that reuses the secret is refused and raises the alarm described under connecting the app. The hub keeps this second chance in memory, so a restart ends it. Within that window the address is the only thing that ties a retry to the display, so something else holding the setup secret on the same address (the same computer, or behind the same router as seen by the hub) could take the display's place; the display would then show that it needs setting up again. A refused attempt raises the alarm but doesn't end the display's own second chance. Keep the setup secret as private as before, and delete a saved setup file once the display is set up.
5. **Revoking a display:** remove it in the app. Its token stops working on the next poll, and the display shows that it needs setting up again. It never held a provider credential.

## On the Pi

- The service runs as its own `display-hub` user with no capabilities, a read-only view of the system, private `/tmp` and devices, a system-call filter, and only local network addresses. `systemd-analyze security` rates it 1.0 ("OK").
- `/var/lib/display-hub` is 0700 and the key 0600. `hubd check` reports a data folder others can read.
- **Backups contain the private key.** `hubd backup` writes them 0700/0600 and says so. Keep copies off the Pi somewhere private.
- `hubd restore` refuses while the hub runs, and moves whatever it replaces aside instead of deleting it.
- `hubd display-bundle` writes a setup file, owner-only, for adding a display from the Pi itself. It works once, within 10 minutes. The official Display firmware takes its setup only over USB, so a setup file is for the simulator, or for another maker's display whose instructions say it can load one.
- **Display firmware packages** are in `/var/lib/display-hub/firmware/` (0700), each file 0600 and named by its SHA-256. The hub checks every upload in full before keeping it, but a display never relies on that: it checks the signature with its own keys. Packages aren't in backups; they can be uploaded again.
- **Helpers on the Pi** run apart from the hub (next section).

## Helpers on the Pi

A helper fetches data from the internet, so it is the part most likely to meet something hostile, and it may be someone else's code. The hub never touches the internet and holds the key every display and computer trusts, so a helper on the same Pi must never be able to reach it. `display-hub-helper` (installed by `install.sh`) runs each helper through `display-hub-helper@.service` and its timer:

- **Its own user, made up for it.** systemd's `DynamicUser=` gives each helper its own throwaway user (`dh-helper-<name>`), never the hub's and never another helper's. Its only writable place is its own folder, `/var/lib/private/display-hub-helper-<name>` (0700), which holds the hub's address and key hash and the token (0600). systemd shows each helper only its own folder.
- **The hub out of sight.** `/var/lib/display-hub`, `/etc/display-hub` and `/var/backups/display-hub` are made inaccessible, on top of their own permissions. The hub's process is hidden (`ProtectProc=invisible`), and so is most of `/proc`.
- **No way up.** No capabilities, no new privileges, no set-user-ID programs, a system-call filter, a read-only system (`ProtectSystem=strict`), no `/home`, private `/tmp`, devices and IPC, its own user namespace, and no changes to the kernel, clock, host name or control groups. Its program is a root-owned copy it can't change. Limits: 2 minutes a run, 128 MB, half a processor, 32 tasks.
- **Network:** IPv4, IPv6 and local sockets (for name lookups) only. It may reach the internet, which is its job, and the hub, on loopback when the hub listens on every address (the default; `hubd pair-helper --local` picks the address). It still pins the hub's key, so the address only says where to look.
- **`MemoryDenyWriteExecute=` is off by default**, because it breaks programs that compile code as they run (Node.js, Java, PyPy, LuaJIT) and some Python packages. A shell or plain Python helper can have it with a drop-in ([deploy-raspberry-pi.md](deploy-raspberry-pi.md#your-own-helper)).
- **The helper code never rests anywhere.** `display-hub-helper add` makes it with `hubd pair-helper` and passes it on standard input to `hub-send login`, which runs inside the helper's own sandbox (`systemd-run --pipe`, with every sandbox setting of the helper's unit), so the token is created by and belongs to the helper's user. The helper code is never in a command line, an environment variable, a file or the journal. The container test checks the journal and the helper's folder for it.
- **`systemd-analyze security`** rates the helper's unit 1.1 ("OK"), against 1.0 for the hub. The difference is the internet access a helper needs.
- **Cutting one off:** `display-hub-helper remove <name>` stops it, revokes it on the hub with `hubd helper revoke`, and deletes its program, folder and token.

The container test (`tools/pi-container-test/run.sh`) runs a probe helper that tries each of these: it can't read the hub's key, data, settings or backups, another helper's token, change its own program or `hub-send`, write outside its folder, see the hub's process, or send to another helper's feed.

What it doesn't stop: a helper can reach other devices on your network, as any program on the Pi can, and whatever it sends to its own feeds is shown. Someone with root on the Pi can do anything, as before.

## The desktop app

- **The admin token** goes to the operating system's credential store: Windows Credential Manager, the macOS keychain, or the Secret Service on Linux. The app checks the store works before connecting, so the hub never issues a token the computer can't keep, and it never falls back to a file.
- **`manager.json`** (in `%AppData%\display-hub\` on Windows) holds no token or password: the hub's address, port and key hash, the computer's name, when it connected, whether you hid the setup checklist, and which official Display firmware files the app has copied to the hub. A test checks no token reaches it. It also holds the codes described in [The chip's id](#the-chips-id).
- **The pairing code** is cleared from the clipboard as soon as it's pasted, and from the field once used.
- **Wi-Fi passwords** show as dots, can't be copied out of the field, and are wiped from memory once the setup details are built. **Copy diagnostics** includes no credential, secret or Wi-Fi detail.
- **Setup details over USB** go only to the port you choose. **Save as a file…** writes a file you should delete once the display has checked in; the app says so. The official Display firmware takes its setup only over USB: a saved file is for the simulator, or for another maker's display whose instructions say it can load one.
- **What it talks to:** only the hub it is connected to, pinned by key. It makes no other network requests and collects nothing.

## Imported template files

A template file made by someone else is untrusted ([templates.md](templates.md#importing-a-template-file)).

- **What the app checks:** the size (at most 16 KB, and no more than that is read), that it is JSON in the template format, that no text or field name holds hidden characters, that it makes at most 10 pages of kinds the app knows, that it doesn't use a built-in template's name, and that every field and sample keeps to the rules. A file that fails is refused whole.
- **It is data, never run.** Its words are shown as plain text, never as links.
- **A Custom layout design is data too.** It places a small fixed set of parts on the middle of the page; the display still draws the quality label, title, note and age line. Its words can say anything, including something false, so the warning below covers it.
- **This does not make a file trustworthy.** What it says may be untrue, and it can name the feed a helper already sends to, so that its page shows those figures. Add a file only if you trust where it came from.
- **The setup command is left out.** An imported file's setup command and help are never shown, copied or saved, because a command from a stranger's file could harm your computer. Its sample figures never go into a command you copy either.
- **Saved copies** are kept beside `manager.json`, under names the app makes from each template's `id`, and are checked again on every start. One that no longer passes is left out, not deleted.
- **Exports** hold no live figures. An export of a page whose template is on this computer holds the template's questions, not your answers to them. If this computer doesn't have the page's template, the page's title and feed name go in as they are, and they may have been made from your answers: check both before sharing.

## Custom layout pages

- **A helper can only fill a design, never change it.** It sends a flat list of figures (words, numbers or `null`). A figure is used as it is: braces or JSON inside it are drawn as words. It can fill a text with up to 280 characters, choose a colour the design left open and make a page taller, and nothing more.
- **Limits are checked more than once:** by the app before importing, by the hub before storing and again when it builds a page, and by the display before drawing ([templates.md](templates.md#the-parts-of-a-design) lists them). Hidden characters are refused in a design, a figure and a key.
- **A page a display can't draw** becomes the "can't show this" card, and the other pages still show.
- **The hub's answer** to a helper names figures its pages' designs want and figures none of them use, from the pages of its own feed only.

## Helpers (`hub-send`, and the helper on a computer, `usage-helper`)

- **What it reads:** only what Claude Code passes its status line on stdin, and what `codex app-server` answers. It reads no browser data, passwords or other apps' tokens, and calls no provider endpoint itself ([providers.md](providers.md)).
- **What it holds:** a helper token (`dhc_`), in the OS credential store by default. `connection.json` has only the hub's address and key hash. The helper code is read from stdin, never the command line, so it stays out of shell history and process lists.
- **The file store:** a headless Linux service with no keyring (a Raspberry Pi helper under systemd) can ask `hub-send` for `--store file` (or `HUB_SEND_STORE=file`) instead. The token is then the file `token` in the helper's folder, created owner-only (0600) in an owner-only folder (0700), by writing a new file and renaming it into place. `hub-send` refuses to use it if it is a link, belongs to another user, or can be read by its group or anyone else. It is Unix only, and never chosen unless asked for.
- **What its token can do:** send page content to the feeds it is allowed to send to (for the helper on a computer, Claude Max's, ChatGPT Plus's or both), and only to pages of those feeds whose data comes from **A helper** and whose kind matches. The hub refuses other feeds (403), content dated more than five minutes ahead, and content that breaks the page rules, such as shares outside 0–100 or a page over 3072 bytes. It can't read anything, change pages, or act as an admin or a display. `usage-helper` also checks the figures against the service's windows before sending them.
- **Cutting it off:** **Hub**, **Helpers**, **Remove** in the app, or `hubd helper revoke <id>` on the Pi (`hubd helper list` shows the ids). Its token stops working at once. `logout` (`usage-helper logout` or `hub-send logout`) deletes it from that computer.
- **Helper codes** work once, within 10 minutes. A reused helper code is recorded as an `ALARM_` audit event, as pairing codes are.

## Credentials

| Credential | Who holds it | Can do | Stored on the hub as |
|---|---|---|---|
| Admin token `dha_` | Desktop app (OS credential store) | Everything under `/v1/admin/`, which alone can rename or replace a display, or say which display used a setup secret | SHA-256 hash |
| Device token `dhd_` | One display (encrypted NVS) | Read the snapshot, send heartbeats, as itself only | SHA-256 hash |
| Helper token `dhc_` | A helper, such as the helper on a computer, `usage-helper` (OS credential store, or an owner-only file for headless `hub-send`) | Send page content to the feeds it is allowed to send to, for pages whose data comes from **A helper** and whose kind matches. Nothing else. | SHA-256 hash |
| Publisher token `dhp_` | A firmware maker's `hub-firmware` (OS credential store, or an owner-only file on a headless Linux build machine) | Upload Display firmware packages and list them. Nothing installs without the owner starting an update and the display's own checks. | SHA-256 hash |
| Pairing and enrolment secrets | Pairing code, publisher code, bundle | Exchanged once for a token, within 10 minutes | SHA-256 hash |

- Each token type has its own prefix. A token used on another role's route gets `403`.
- Tokens and one-time secrets come from the OS's secure random source. They are held in types that print as `[redacted]` and are zeroed on drop.
- They are never written to logs. Request logs record the method, path, status, time and source address only. A test captures every log line at TRACE level, from every crate, while connecting, enrolling and revoking, and finds no secret.

## The chip's id

In its answer to `hello` over USB, a display may give `chip_id`: a code of 16 lower-case hexadecimal characters worked out from the chip's id, not the id itself, so that the same board can be recognised again over the cable. It goes over USB only. It is never sent to the hub, written to a log or put in a package.

**The app also keeps this code on your computer.** It works the code out itself from the chip over the cable, and keeps it in its settings file (`manager.json`), beside the display it set up, so that it can notice a wrong board before a reinstall erases it. It isn't sent to the hub. The code is not anonymous: it is worked out from the chip's network address (MAC) with no secret, so someone holding a code could find that address by trying them all. A wrong board is noticed only for a display that this app, version 0.2.0 or newer, set up or reinstalled from this computer. Displays set up before that aren't covered until they are next reinstalled. It also needs hub software 0.2.0 or newer, which is what tells the app which display a setup became, so leave the app open until it says that the display has checked in: if you quit it before then, it doesn't remember that board. **Disconnect from hub** deletes the codes kept for that hub's displays.

## Network exposure

- `hubd serve` listens on IPv4 port 8443 by default.
- Before TLS starts, it closes connections from anything except private, link-local and loopback addresses.
- IPv6 is off by default. When it is on, only link-local and unique local sources are accepted, never global addresses, because a home router's IPv6 firewall can't be relied on.
- The systemd unit allows the service only local addresses too (`IPAddressAllow=`), and `deploy/raspberry-pi/nftables-display-hub.conf` can drop other sources before they reach it. There is no UPnP and no port forwarding.
- **Sign-in first:** on a route that needs a token, the hub checks the token before it reads the request's body, so a sender without a valid one never reaches the JSON parser. It throws a refused request's body away unparsed, waiting at most a second for it. Only the pairing and enrolment routes parse a body first, because their one-time secret is in it.
- **Private JSON names:** the JSON library, serde_json, uses member names starting with `$serde_json::private::` for itself: an object with one can be replaced by JSON read from the member's text, which no check on the request has seen. The hub refuses those names in page data, settings, Custom layout designs and figures, and the firmware package reader and the official Display firmware refuse them in a manifest ([firmware-updates.md](firmware-updates.md#the-manifest)).
- **Request limits:** request bodies are limited (2 KiB for displays, 16 KiB for admin, 16 MiB for a firmware upload, which is streamed to disk). Requests time out after 10 seconds (15 minutes for a firmware upload or download, and an upload that sends nothing for 60 seconds is dropped), TLS handshakes after 10 seconds, and headers after 10 seconds. At most 128 connections and 64 requests are handled at once.
- **Display firmware downloads:** only to a display with an open offer for that package, one at a time for each display, at most 2 at once across the hub and 6 starts per display per hour.
- **Display firmware uploads:** a publisher's upload may make room only by removing that publisher's own packages, and each publisher has at most 64 MiB of packages. The same release signed again (the same signer and manifest bytes) is kept as one package, since an ECDSA signature can be changed without the key. Signer labels claiming to be the official Display firmware are refused.
- **Rate limits:** failed sign-ins are limited to 20 a minute per address. Pairing and enrolment attempts, including a display's retries, are limited to 10 per 10 minutes per address. A 128-bit code can't be guessed within those limits.

## Recovery

| What happened | What to do |
|---|---|
| A display is lost or stolen | Remove it in the app. Its token stops working immediately. |
| A display's Wi-Fi password changed | Factory-reset the display, then add it again (new bundle). Its old entry can be removed. |
| The computer with the app is lost | On the Pi: `hubd admin list`, then `hubd admin revoke <id>`, or `revoke-all`. Connect the new computer with `pair-admin`. |
| The Pi's address changed | Nothing. Displays try every address in their bundle, and the key, not the address, identifies the hub. A fixed DHCP lease is still recommended. |
| The SD card failed or the Pi was replaced | Install, then `hubd restore` the latest backup, which includes the identity ([deploy-raspberry-pi.md](deploy-raspberry-pi.md#backups)). Without the identity, every display and admin must be set up again. |
| The key must change (suspected compromise) | Not automated in v0. Stop the hub, move `identity/` and the database aside, start fresh, then connect the app again and re-provision every display. Bundles already have room for two trust anchors, so a later version can roll keys over without re-provisioning. |
| A helper on the Pi misbehaves | `sudo display-hub-helper remove <name>`: it stops, its token is revoked and its files are deleted. |
| A publisher token is stolen | Remove it under **Settings**, **Advanced**. It could only add packages, which install on nothing without the owner starting an update and the display's checks. |
| A pairing or enrolment code appears in the audit log as `ALARM_` | Someone tried a code that had already been used (a display's own retry within its 30 minutes appears as `enrolment_reissued` instead). Check `hubd admin list` and the app's list of displays, and revoke anything you don't recognise. |

## Limitations (stated plainly)

- **Data at rest on the Pi isn't encrypted.** The database and key rely on file permissions and the service user. Anyone with root on the Pi, or the SD card in hand, can read them. Real at-rest encryption on a Pi that boots unattended would need a key-management story (a TPM or secure element), which it doesn't have.
- **The admin token is as safe as the computer's user account.** It sits in the OS credential store, which protects it from other users but not from software running as you.
- **The pairing code is only as safe as where you paste it.** The app clears the clipboard after reading it. It expires after 10 minutes and works once.
- **Display-side protections are the firmware's job:** encrypted NVS, factory reset, and refusing a second bundle. They are specified here, in `docs/protocol-v1.md` and in `docs/firmware-handoff.md`, and implemented by each display's firmware.
- **Testing:** this has been tested with automated tests and an mbedTLS client on Linux, and the hub has run on a real Raspberry Pi 5. The official Display firmware has been tested on real ESP32-S3 boards: setup over USB, encrypted storage, factory reset, pinned TLS, and signed updates with the trial boot and rollback ([firmware/README.md](../firmware/README.md)).
