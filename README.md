# Display Hub

Little screens around the house that show what you care about: the weather, a bus time, the garden's soil, a reminder, how much of a subscription you've used. Display Hub is the part in the middle that makes them easy.

- **A hub** runs on a small computer that stays on, such as a Raspberry Pi. It keeps the pages and hands them out.
- **Displays** are small ESP32 screens (an ESP32 is a cheap Wi-Fi chip). Each one fetches its pages from the hub over your home Wi-Fi, and swipes between them.
- **The desktop app** (`hub-manager`) sets everything up: it connects to the hub, adds displays over a USB cable, chooses which pages each one shows, and installs Display firmware (the software inside a display) and updates it over Wi-Fi.
- **Helpers** are small programs that collect data and send it to the hub through one simple door (`hub-send`). Anyone can write one.

Everything stays on your own network. The hub never goes on the internet, nothing goes through a cloud service, and each display trusts only your hub. Every figure on a screen says where it came from: typed in, reported, estimated or demo.

```text
 Your computer                      Always-on computer                  Displays
 ┌──────────────┐  set-up, HTTPS   ┌──────────────────┐   HTTPS        ┌──────────────┐
 │ hub-manager  │ ────────────────▶│ hubd (the hub)   │◀────────────── │ ESP32 screen │
 └──────────────┘                  └──────────────────┘  every few     └──────────────┘
                                            ▲              minutes
 helpers, on any computer or on the hub ────┘ send data with hub-send
```

The app doesn't need to stay open. When your computer is off, the displays keep working, and if the hub goes quiet they show the last pages they had, with their age.

![The Display Hub app's Displays screen: a card for each display, with a preview of one of its pages and ticks that choose which pages it shows.](docs/images/displays.png)

*The pictures on this page use made-up data.*

## What you need

- **An always-on computer for the hub.** A Raspberry Pi is recommended: the hub is tested on a Raspberry Pi 5 with Raspberry Pi OS Lite (64-bit).
- **A display.** The first supported one is the Waveshare ESP32-S3-Touch-AMOLED-1.8, the V2 board (the revision is marked on the back), with a USB-C cable to set it up. The desktop app installs its official Display firmware, which is in [firmware/](firmware/README.md). Without a board, the display simulator stands in for one.
- **A computer for the app.** Windows 10 or 11 (64-bit), a Mac with Apple silicon (macOS 11 or later), or a recent 64-bit Linux. Windows has had the most use: [Status](#status) says how far each has been tried.
- **Wi-Fi** on 2.4 GHz, which ESP32 displays need, with the hub and the displays on the same network.

## Getting going

<!-- RELEASE DOWNLOADS: where the ready-made downloads are. -->
> **Ready-made downloads** for Windows, Apple silicon Macs, Linux and the Raspberry Pi hub are on the [releases page](https://github.com/penguin97040/display-hub/releases). They're previews: Display Hub works, but it's young, so expect rough edges. [Installing Display Hub](docs/install.md) says how to check them, open them and set up the hub with one line. Or build Display Hub from this repository, as below.
<!-- END RELEASE DOWNLOADS -->

You need [Rust](https://rustup.rs). `rust-toolchain.toml` pins the version, and `cargo` installs it the first time.

1. **Try it on one computer first, in two terminals.** This is a demo hub with sample pages and no security, on this computer only:

   ```sh
   cargo run -p hubd -- dev
   cargo run -p display-simulator -- poll --max-wait 10
   ```

   The simulator prints what a display would show for each page, with where its figures came from (`DEMO` here) and their age. Stop the hub and it switches to its saved pages, marked stale. Start the hub again and it reconnects.

2. **Put the hub on a Raspberry Pi.** [docs/deploy-raspberry-pi.md](docs/deploy-raspberry-pi.md) walks through it, from building the files to backups.

3. **Run the desktop app** and connect it to the hub. [docs/developer-setup.md](docs/developer-setup.md) has what Linux and Windows need to build it, and [docs/windows-testing.md](docs/windows-testing.md) is a step-by-step tour of the app with a simulated display.

## Pages

A page is what a display shows on one screen. Each page has a title and a **kind**:

- one of four ready-made shapes: a **meter** (up to six bars), a **big number**, a **short text** or a **list**; or
- a **Custom layout**: words, numbers, bars and boxes placed by a design you import, filled with figures from a helper. It needs hub software 0.2.0 and Display firmware 0.2.0; a display with older Display firmware says it can't show that page and shows its others as usual; or
- a **custom** kind of your own, such as `nearby-flights/1`, drawn by Display firmware that knows it.

A page's content can be typed in from the app, sent by a helper, or sample content for trying things out (a Custom layout page can't be typed in). The app adds pages from **templates**: ready-made page sets with a short form, such as "Pi status" or "Usage limits". It can also import a template from a file someone made (**Import a template file…**), and save a page as one (**Export as a file…**), without your live figures. It also makes a page for a helper of your own: you give the kind and the feed, and it shows how to feed it.

![The Pages screen with a Custom layout page selected, showing a picture of how a display draws it.](docs/images/custom-layout.png)

![The dialog that asks whether to add the page in a template file, with a picture made from the file's sample figures.](docs/images/import-template.png)

Each display can show any of the hub's pages. They all share one page order today; a separate order for each display is being considered.

## For makers

You can build on Display Hub without changing it: a **helper** that sends your own data, a **template** that offers pages with a short form, or **Display firmware** for a new kind of display. Start with [BUILDING-A-DISPLAY.md](BUILDING-A-DISPLAY.md). There is a starter helper to copy in [starters/helper/](starters/helper/).

### Using an AI agent

Copy this, paste it into your agent, then say what display you want.

```text
I want to build something for Display Hub, an open-source system of small home displays:
https://github.com/penguin97040/display-hub

Read the repository first, in this order: README.md, then BUILDING-A-DISPLAY.md, then the
documents it points to for what I am making (docs/helpers.md for a helper, docs/templates.md
for a template, and docs/protocol-v1.md, docs/firmware-handoff.md and docs/firmware-updates.md
for Display firmware). docs/protocol-v1.md is the contract between the hub and a display.
Follow "The rules not to break" in BUILDING-A-DISPLAY.md exactly.

Then build what fits what I describe:
- a helper: a small program that collects data and sends it to a page with hub-send
  (start from starters/helper/);
- a template: a JSON file that describes pages and a short settings form;
- Display firmware for a display that Display Hub doesn't support yet, signed with hub-firmware
  (start from the official Display firmware in firmware/, and read firmware/README.md).

Before writing code, ask me what I want to see and on which display. Keep it simple and
explain things in plain words. Never ask me to paste a token, pairing code or password into
this chat: I will paste those into the terminal myself when a command asks for one.

You are done when the checks in "The finish line" of BUILDING-A-DISPLAY.md pass for what you
built. For a helper: it sends to a real hub (hubd serve with a scratch data folder) through
hub-send, and the page shows in display-simulator. For Display firmware: it passes the conformance
vectors in protocol/v1, behaves like display-simulator, and its Display firmware file passes
hub-firmware inspect. If you changed anything in the Display Hub repository itself, cargo test
must pass too. Then tell me exactly what you ran and what happened.

What I want:
```

To get a page designed for you, copy this one instead. The agent makes a template file, which you import in the app:

```text
I want you to design a page for my Display Hub, an open-source system of small home displays:
https://github.com/penguin97040/display-hub

Read docs/templates.md (the part on Custom layout pages) and docs/helpers.md first, and
"Describing pages" in BUILDING-A-DISPLAY.md.

Then ask me what I want to see, where the figures come from, and how often they change.

Write one template file, <name>.json, with "format": 1 and an "id" of its own, not one of the
built-in ones. For a design of my own, make a page of kind "layout", using only the parts, sizes
and colours in docs/templates.md. If one of the ready-made kinds (text, big_number, meter, list)
says it all, use that instead. Give each page "sample" figures that are made up but realistic,
with the longest words I am likely to see. Leave out "setup": the app never shows it for an
imported file.

If the figures should arrive by themselves, give the page "source": "helper" and a "feed", and
also write a small helper that collects them and sends only the figures (start from
starters/helper/). For a "layout" page it sends them with
  hub-send page <feed> --kind layout --data -
Send null for anything it doesn't know.

Check the template before you give it to me:
  cargo run -p display-simulator -- template <name>.json --svg <name>.svg
Fix everything it reports, then look at the picture. Shorten the design if the page is taller
than the screen.

Never ask me to paste a token, pairing code or password into this chat: I will paste those into
the terminal myself when a command asks for one. Explain things in plain words.

When the file is ready, tell me to open Display Hub, choose Pages, New page, then
Import a template file…, and choose it. If the app refuses the file, ask me to press
Copy details and paste what it gives you (or, if there is no such button, to tell you what the
app says). Then fix the file.

What I want:
```

A Custom layout page needs hub software 0.2.0 and Display firmware 0.2.0.

## Status

This is under active development. The first releases are previews: they work, but expect rough edges. [docs/architecture.md](docs/architecture.md) explains how it fits together.

| Part | Where it stands |
|---|---|
| The hub, `hubd` | Working: HTTPS with a pinned identity, pairing codes, displays, pages, helpers and Display firmware files. Tested on a Raspberry Pi 5, in Raspberry Pi OS containers, and with an mbedTLS client (the TLS library ESP32 Display firmware uses). A real Pi has been upgraded from 0.1.1 to a test build of 0.2.0 and kept its key, pages and displays. |
| The desktop app, `hub-manager` | Working: connecting to the hub, pages from templates and for your own helpers, typed-in content, which pages each display shows, adding and renaming displays, and installing, reinstalling and updating Display firmware. Adding and updating a display have been tried with the simulator and with real displays running the official Display firmware. Renaming a display, and reinstalling one so that it keeps its name and pages, have been tried with a real display. A reinstall notices that the wrong board is plugged in only for a display that this app, version 0.2.0 or newer, set up or reinstalled from this computer, with hub software 0.2.0 or newer. Displays set up before that aren't covered until they are next reinstalled. That stop hasn't been tried with a real board. |
| The app on each system | **Windows:** used with a real Pi and real displays. **macOS:** built and tested automatically. An early download was opened on a Mac; the screens as they are now, and adding a display from a Mac, haven't been tried there. **Linux:** built and tested automatically, and run only on a simulated screen: no person has opened it on a real desktop. |
| Custom layout pages | Working in the hub, the app, the simulator and the official Display firmware 0.2.0, and shown on real displays. |
| Display protocol v1 (`docs/protocol-v1.md`, `protocol/v1`) | Written, with JSON Schemas, examples and conformance vectors. `display-simulator` is the reference display. |
| Helpers: `hub-send` and helpers on the Pi | Working, tested against a real hub. Helpers on the Pi each run in a sandbox of their own: [docs/helpers.md](docs/helpers.md). |
| Templates | The built-in templates work in the app, and it can import a template file and export a page as one: [docs/templates.md](docs/templates.md). Importing has been tried in the app with a real hub; exporting has only been tested automatically. |
| Signed Display firmware updates | The hub, the app, the signing tool (`hub-firmware`) and the simulator are done: [docs/firmware-updates.md](docs/firmware-updates.md). An update has been delivered to the simulator through a real Pi, and to real displays running the official Display firmware, including going back by itself after a failed trial boot. |
| Official Display firmware for the Waveshare ESP32-S3-Touch-AMOLED-1.8 | Working, on the V2 board: [firmware/README.md](firmware/README.md). Tested on real boards: setup over USB, encrypted storage, Wi-Fi, enrolment, pages, factory reset and signed updates with rollback. It comes with the app downloads. |
| The usage-limits example (`apps/usage-helper`, `crates/usage`) | Forwards subscription usage figures that tools on your computer already report. Tested against stand-ins, not yet with the live tools: [docs/providers.md](docs/providers.md). |

[docs/developer-setup.md](docs/developer-setup.md) covers building, testing and the platform details, and [docs/security.md](docs/security.md) how it is kept safe. To report a security problem, see [SECURITY.md](SECURITY.md).

## Licence

MIT, in [LICENSE](LICENSE). The Geist fonts in `assets/fonts` are under the SIL Open Font License (`assets/fonts/OFL-Geist.txt`). `vendor/gpui-pre-windows` is Apache-2.0, as described in [vendor/README.md](vendor/README.md). Every download also carries [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt), with the licences and copyright notices of the other people's work in it: the fonts, the parts of the official Display firmware and the Rust crates.
