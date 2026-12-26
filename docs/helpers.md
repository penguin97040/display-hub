# Helpers: sending your own data to a page

A **helper** is anything that collects a number or a line of text somewhere and sends it to your hub: a script on a Raspberry Pi reading a soil sensor, a weather job, a build checker. The hub keeps the page and the displays show it. The hub doesn't care where the data came from.

A helper is allowed to send to one or more **feeds**. A feed is just a name, such as `garden-weather`. A page is fed by a feed when its source is a helper and it names the feed. Whatever a helper sends to a feed goes to every page of that feed whose kind matches.

### Pages for a helper

The app makes helper pages from **templates** ([templates.md](templates.md)), such as usage limits and `pi-status/1`: in the app, open **Pages**, choose **New page**, then pick a template. A [Custom layout page](#custom-layout-pages) comes from a template file that holds its design. The app makes a page for a feed of your own too: choose **New page**, then **Make a page for it**, and give it a title, a kind (one of the four shapes, or a custom kind such as `nearby-flights/1`) and the feed. It then shows how to feed it, on the hub's Pi or on another computer, with the commands to copy. The hub's admin API can make any page as well: `POST /v1/admin/pages` with, for example, `{"title": "Pi status", "kind": "big_number", "source": "helper", "feed": "pi-status"}`. `tools/pi-container-test/run.sh` shows a complete example. [`starters/helper/`](../starters/helper/) is a helper to copy, and [BUILDING-A-DISPLAY.md](../BUILDING-A-DISPLAY.md) is the place to start.

## Connecting a helper

1. Make a helper code: on the hub, run `hubd pair-helper --feed garden-weather` (repeat `--feed` for more feeds). The app makes one too, for the usage feeds or any other: open **Hub**, choose **Connect a helper**, tick the feeds (or type them), then **Create helper code**.
2. On the helper's computer, run `hub-send login` and paste the helper code when asked. It is read from standard input, never from the command line, and works once, within 10 minutes.

`hub-send status` shows the hub, the feeds this helper may send to and recent activity. `hub-send logout` forgets the hub. To cut the helper off at the hub, remove it in the app under **Hub**, **Helpers**, or on the hub run `hubd helper list`, then `hubd helper revoke <id>`.

**A helper on the hub's own Raspberry Pi** needs none of these steps: `sudo display-hub-helper add <name> --run <program>` connects it, runs it on a timer and keeps it in a sandbox of its own, away from the hub's keys and data. See [Helpers on the Pi](deploy-raspberry-pi.md#helpers-on-the-pi).

## Sending

The door is `PUT /v1/helper/feeds/{feed}` with the helper token. The body is a whole page body:

```json
{ "kind": "big_number", "data": { "value": 21.5, "unit": "°C" }, "collected_at": "2026-11-16T09:30:00Z", "note": "Greenhouse" }
```

`collected_at` and `note` are optional. The hub answers with the pages it updated and the pages of the feed it left alone because they are another kind:

```json
{ "updated": ["greenhouse-temp"], "skipped": ["greenhouse-note"] }
```

The content has to pass the same rules as any page (and 3072 bytes at most). The full list of checks is in [architecture.md](architecture.md#helper-api).

With `hub-send`, the same thing is:

```sh
echo '{"value": 21.5, "unit": "°C"}' | hub-send page garden-weather --kind big_number --data - --note Greenhouse
```

It prints how many pages it updated, such as "Sent to garden-weather. Updated 1 page.", and names any pages it left alone because they are another kind. It exits non-zero with the hub's message if the hub refuses. `--data` takes a file name or `-` for standard input, and `--collected-at` takes a UTC time like `2026-11-16T09:30:00Z`.

A Rust helper can use the `hub_send` library instead: `Profile::login`, `Profile::open` and `Hub::send_page` do the same steps.

## Custom layout pages

A Custom layout page keeps its design on the hub ([templates.md](templates.md#custom-layout-pages)). A helper sends only the figures the design names, as one flat object, and can never change the design. The hub fills them in. It needs hub software 0.2.0; to show the page a display needs Display firmware 0.2.0.

```sh
echo '{"now": 14, "sky": "Showers", "rain": 70}' | hub-send page weather --kind layout --data -
```

Over HTTP it is the same `PUT`, with `"kind": "layout"` and the figures as `data`. A key is a lower-case letter, then lower-case letters, digits or `_`, up to 32 characters, and there are at most 32. Each value is words (1 to 280 characters), a number or `null`.

| What is sent | What happens |
|---|---|
| A key the design names is missing, or `null` | A grey dash (`–` inside a sentence), an empty bar, or the default colour |
| A key the design doesn't name | Ignored, so one feed can fill several pages |
| A bar outside 0 to 100, an unknown colour, words where a number goes, a list, object, `true` or `false` | The whole report is refused, naming the key, and the pages keep their last figures |
| Figures over 4,096 bytes in all, names included and used or not | Refused: "The figures are 4,097 bytes; the most is 4,096." |
| Figures that make the filled-in page over 2,200 bytes | Refused: "With these figures the page is 2,410 bytes; the most is 2,200." |

The other refusals read like these: "rain: a bar needs a number from 0 to 100, or null.", "disk_colour: use text, quiet, good, warning or bad." and "days: a list can't be used here. Send words, a number or null." A report is checked against every page it would fill, and nothing is stored unless all of them pass.

The hub's answer also lists, over every page it updated, the figures a design wants that weren't sent (`missing`) and the figures no design uses (`unused`):

```json
{ "updated": ["weather"], "skipped": [], "missing": ["wind"], "unused": ["humidity"] }
```

`hub-send` prints them:

```text
Sent to weather. Updated 1 page.
The design also wants: wind. It shows a dash, or an empty bar.
Not used by the design: humidity.
```

With several pages on a feed, a figure is `missing` if any page wants it, and `unused` only if none does. A figure sent as `null` isn't missing, and one that only sets a colour isn't listed, since leaving it out is normal. With two or more, the line ends "They show dashes, or empty bars." A figure is only ever drawn as words or a number: braces or JSON inside it change nothing.

## Reading the pages' settings

A page made from a template keeps the owner's answers to its form, its **settings** ([templates.md](templates.md)), such as which garden bed or which service. A helper can read the settings of the pages it fills, so one program can serve pages set up in different ways:

`GET /v1/helper/feeds/{feed}/settings` with the helper token answers, for each page of the feed whose source is a helper, in page order:

```json
{ "pages": [
    { "page_id": "garden-north", "template": "garden/1", "settings": { "bed": "north", "depth": 10 } },
    { "page_id": "greenhouse-temp", "template": null, "settings": {} }
] }
```

A page made without a template has `template: null` and empty settings. With `hub-send`, `hub-send settings garden-weather` prints the same, and a Rust helper can call `Hub::settings`.

Settings are not secret: every helper of the feed can read them. Keep API keys and passwords on the helper's own computer, never in a page's settings.

## Own feeds only

A helper's token can write only to the feeds it is allowed to send to, and only to pages whose source is a helper and whose kind matches what it sent. The only thing it can read is the settings of those pages, as above. It can't read pages' content, change pages, or act as an admin or a display. A feed it isn't allowed to send to is refused with a 403, for reading and for sending.

## Headless services: the file store

By default the token goes in the computer's credential store (Windows Credential Manager, or the Secret Service on Linux). A headless Linux service, such as a Raspberry Pi helper under systemd, usually has no keyring. For that, use the file store, on Unix only:

```sh
hub-send --store file --config-dir /var/lib/garden-helper login
```

or set `HUB_SEND_STORE=file` and `HUB_SEND_DIR=/var/lib/garden-helper` for the service. The token is then the file `token` in that folder. It is created owner-only (0600) in an owner-only folder (0700). `hub-send` refuses to use it if another user owns it, if it is a link, or if its group or anyone else can read it. Don't put the folder somewhere other users can reach, and run the service as the user that logged in.

## Where things are kept

The settings are in `<your config folder>/display-hub/hub-send/` unless `--config-dir` or `HUB_SEND_DIR` says otherwise: the hub's address and key hash in `connection.json` (no secrets), and a small rotating `helper.log`. The token is never in the log or in anything `hub-send` prints.
