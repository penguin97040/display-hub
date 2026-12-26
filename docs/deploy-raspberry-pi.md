# Running the hub on a Raspberry Pi

`hubd` runs on a Raspberry Pi 5 (a Pi 4 works too) as a systemd service, around the clock. Displays and the desktop app reach it over HTTPS on port 8443 on your local network.

**What has been tested:** the installer, the service, restarts, a crash, a network cut, a reboot, a bad setting, backup and restore, helpers in their sandboxes, an upgrade and an uninstall. They ran in Debian Bookworm and Trixie containers with systemd (`tools/pi-container-test/run.sh`, also in CI). The ARM64 binaries were also run under emulation against Bookworm's and Trixie's own C libraries. It has also been installed and upgraded several times on a real Raspberry Pi 5 running Trixie. The [last section](#on-a-real-pi) says what has been tried there and what hasn't.

## What you need

- A Raspberry Pi running **Raspberry Pi OS Lite (64-bit)**, Bookworm or Trixie, with SSH turned on. In Raspberry Pi Imager, choose the OS, then **Edit settings**: set a host name (`raspberrypi` is assumed below), a user, Wi-Fi or Ethernet, and **Enable SSH** with a password or your public key.
- The Pi and your computer on the same network.
- **Recommended:** a fixed address for the Pi. In your router's settings, reserve its current address for it (often called a "DHCP reservation" or "static lease").

## 1. Connect over SSH, and check the Pi's key

From PowerShell on Windows (OpenSSH is built in), or a terminal elsewhere:

```powershell
ssh <user>@raspberrypi.local
```

The first time, SSH shows the Pi's key fingerprint (a short code that identifies the key) and asks whether to trust it. **This check matters:** the pairing code you'll copy over this connection carries the hub's key, so connecting is only as trustworthy as this SSH connection. If you can, compare it with the fingerprint shown on the Pi's own screen and keyboard: `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub`.

## 2. Install with one line

The desktop app from a [release](https://github.com/penguin97040/display-hub/releases) shows one line in first-time setup (**Install the hub**), with a **Copy command** button. The notes on the release page show the same line. Paste it into the Pi's terminal, over the SSH connection from step 1. It looks like this, with the release's number where `<version>` is and the real checksum (a short code that proves the download is the right file) where `<checksum>` is:

```sh
d=$(mktemp -d) && cd "$d" && curl -fsSL -o 'display-hub-pi-arm64-<version>.tar.gz' 'https://github.com/penguin97040/display-hub/releases/download/v<version>/display-hub-pi-arm64-<version>.tar.gz' && echo '<checksum>  display-hub-pi-arm64-<version>.tar.gz' | sha256sum -c - && tar -xzf 'display-hub-pi-arm64-<version>.tar.gz' && sudo bash display-hub-pi/install.sh
```

It downloads that release's `display-hub-pi` folder into a new, private folder under `/tmp`, checks it against the checksum built into the app, and only if it matches, unpacks it and runs the installer. [Installing Display Hub](install.md#4-set-up-the-hub-on-the-pi) explains each part. A developer build of the app, made from this repository, has no download to point at, so it shows only the last part: then copy the files over yourself (step 3).

### What the installer does

1. Creates a `display-hub` system user with no login.
2. Installs `/usr/local/bin/hubd`, plus `/etc/display-hub/hubd.toml` if you don't have one.
3. Installs the hardened `display-hub.service` (systemd rates its exposure 1.0, "OK"), then enables and starts it.
4. Installs what helpers need: `hub-send`, the `display-hub-helper` command and the example helper. It turns no helper on (see [Helpers on the Pi](#helpers-on-the-pi)).
5. Keeps a copy of itself and of the optional firewall rule in `/usr/local/share/display-hub/`, so the folder it ran from can be deleted (see [Removing](#removing) and [the firewall](#5-optional-settings-and-firewall)).
6. On first start, the hub makes its identity: an ECDSA key and certificate in `/var/lib/display-hub/identity/`, readable only by the service.
7. Prints `hubd check`. An unsynchronised clock is normal for a minute after boot.
8. On a first install only, ends by printing a pairing code (the `dh1.…` line), ready for step 4. It is shown on the terminal only: the installer doesn't save it or send it to the log. An upgrade doesn't print one.

## 3. Or copy the files over yourself

Use this instead of step 2 to install your own build, a CI build, or a Pi that can't reach GitHub.

You need a folder holding the two ARM64 programs, `hubd` (the hub) and `hub-send` (for helpers), and everything in `deploy/raspberry-pi/`: `install.sh`, `display-hub.service`, `hubd.toml`, `nftables-display-hub.conf`, the helper tools `display-hub-helper`, `display-hub-helper@.service` and `display-hub-helper@.timer`, and the `helpers` folder.

- **Ready-made:** a release's `display-hub-pi-arm64-<version>.tar.gz` unpacks to that folder (check it against the release's `SHA256SUMS`). If `dist\display-hub-pi\` exists in your checkout, that's the folder too. CI also makes it for every push: the `display-hub-raspberry-pi-arm64` artefact on the run's page on GitHub. Unzip it; it doesn't matter that the download loses the programs' "executable" marks, because the installer sets them.
- **Or build it** on Linux, with [zig](https://ziglang.org) and `cargo install cargo-zigbuild`:

  ```sh
  cargo zigbuild --release --locked -p hubd -p hub-send --target aarch64-unknown-linux-gnu.2.36
  mkdir display-hub-pi
  cp -r deploy/raspberry-pi/. display-hub-pi/
  cp target/aarch64-unknown-linux-gnu/release/hubd target/aarch64-unknown-linux-gnu/release/hub-send display-hub-pi/
  ```

  The `.2.36` suffix builds against the C library of Raspberry Pi OS Bookworm, so one build runs on Bookworm and Trixie. A program built on the Pi itself, or by a newer distribution, may not run on Bookworm.

Copy it over from a terminal on your computer (not the one connected to the Pi), then connect again:

```powershell
scp -r dist\display-hub-pi <user>@raspberrypi.local:
ssh <user>@raspberrypi.local
```

Then on the Pi, from the folder you land in (your home folder), run:

```sh
sudo bash display-hub-pi/install.sh
```

It does what step 2's installer does ([above](#what-the-installer-does)).

## 4. Connect the desktop app

After a first install, the installer has just printed a pairing code: skip to the copying below. If it has run out (it lasts 10 minutes), or you are connecting another computer, make a new one on the Pi:

```sh
sudo -u display-hub hubd pair-admin
```

Copy the `dh1.…` line, paste it into the app (step 3 of setup, **Connect this app**) and choose **Connect to hub**. It works once, within 10 minutes. The app then remembers the hub, and connects to it by the address in the code (`raspberrypi.local` by default).

Some computers can't look up `.local` names, especially Windows with a VPN connected, or a computer on two networks at once (for example Ethernet and Wi-Fi). If the app says it can't find the hub's name, make a pairing code with the Pi's address instead (`hostname -I` on the Pi shows it): `sudo -u display-hub hubd pair-admin --host 192.168.1.20`. `pair-admin` prints this command for you when the hub knows its address (see `advertise_hosts` below).

## 5. Optional: settings and firewall

- **`/etc/display-hub/hubd.toml`** explains each setting. The one most worth setting is `advertise_hosts`: put the Pi's fixed address after its `.local` name. Displays try those addresses in order, and an ESP32 may not resolve `.local` names. Restart afterwards with `sudo systemctl restart display-hub`.
- **Firewall:** hubd already refuses connections from outside your local network, and the service is limited to local addresses as well. To stop such connections even earlier, run:

  ```sh
  sudo apt install nftables
  sudo nft -f /usr/local/share/display-hub/nftables-display-hub.conf
  ```

  The installer keeps that file there, and an upgrade replaces it with the new one. An upgrade does not reload the rule: a changed rule takes effect only after a reboot or after you load it again. If you loaded it by hand as above, run `sudo nft -f /usr/local/share/display-hub/nftables-display-hub.conf`. If you added the `include` line below, run `sudo nft -f /etc/nftables.conf`. The rule is lost on reboot unless you add this line to the end of `/etc/nftables.conf`, then run `sudo systemctl enable nftables`:

  ```text
  include "/usr/local/share/display-hub/nftables-display-hub.conf"
  ```
- **No port forwarding.** The hub is for your local network only. Never forward 8443 on your router.

## Helpers on the Pi

A **helper** is a small program that fetches something, such as the weather or flights overhead, and sends it to a page on the hub ([helpers.md](helpers.md)). The Pi can run helpers too, next to the hub. The `display-hub-helper` command sets each one up to run every few minutes, kept well apart from the hub:

- Each helper runs as its own throwaway user, made up by systemd for each run, with its own private folder.
- It can reach the internet and the hub, but it can't see the hub's key, data, settings or backups, another helper's folder, your home folder, or the hub's process. It can't change its own program, or anything else on the Pi.
- Its pass to the hub only lets it send to its own feeds. If a helper goes wrong, the worst it can do is put wrong figures on its own pages.

### Try the example

The example helper sends the Pi's CPU temperature as a "big number" page. On the Pi:

```sh
sudo display-hub-helper add pi-status --run /usr/local/share/display-hub/helpers/pi-status
```

It connects the helper to the hub, runs it once and shows what happened. From then on it runs every 5 minutes, and after every restart.

The hub shows what a helper sends on pages of the same kind whose content comes from a helper (**A helper** under **Where the data comes from** in the app) and whose feed is the helper's, here `pi-status`. "Sent to pi-status. Updated 1 page." means such a page exists and now has the temperature.

**Making the page:** in the desktop app, open **Pages**, choose **New page**, then **Pi status**, then **Add page**. The app then shows the command above with a **Copy command** button. Run it once on the Pi. Until it has run, the page says "Waiting for its helper". (For developers: `POST /v1/admin/pages` with `{"title": "Pi status", "kind": "big_number", "source": "helper", "feed": "pi-status"}` makes the same page; `tools/pi-container-test/run.sh` does this.)

### Your own helper

A helper can be any program that runs on its own, without anyone typing at it: a shell script or a Python script, for instance. [`starters/helper/`](../starters/helper/) is one to copy. It sends a page with `hub-send`, for example:

```sh
echo '{"value": 21.5, "unit": "°C"}' | hub-send page garden-weather --kind big_number --data -
```

The example in `/usr/local/share/display-hub/helpers/pi-status` is a good start. Copy it, change it, then set it up:

```sh
sudo display-hub-helper add garden-weather --run /home/<user>/garden-weather --every 15min
```

- **The name** (here `garden-weather`) is lower case, with letters, digits and single hyphens, 20 characters at most. It is also the feed the helper sends to. To send to other feeds, add `--feed <feed>` for each.
- **`--every`** is how often it runs: 5 minutes unless you say, between once a minute and once a day (`1min`, `15min`, `2h`, `1d`).
- **The program is copied**, so changing your file later changes nothing until you run `sudo display-hub-helper update garden-weather --run /home/<user>/garden-weather`. It stays connected to the hub.
- **What it gets:** `DISPLAY_HUB_HELPER` (its name), `DISPLAY_HUB_FEEDS` (its feeds, separated by spaces) and its own folder, `HUB_SEND_DIR`, where it may keep files between runs.
- **Limits:** each run has 2 minutes, 128 MB of memory and half of one processor. It can't read `/home`, and most of `/proc` is hidden (for example `/proc/loadavg`). It may reach other devices on your network as well as the internet.
- **A program that needs a password or key of its own**, such as a weather service's API key, isn't covered by `display-hub-helper` yet.
- **Tighter still:** a helper that is a shell or plain Python script can also be stopped from making code at run time. Run `sudo systemctl edit display-hub-helper@garden-weather.service`, add the two lines `[Service]` and `MemoryDenyWriteExecute=yes`, save, then `sudo display-hub-helper run-now garden-weather` to check it still works. It's off by default because it breaks Node.js, Java and some Python packages.

### Looking after helpers

| To | Run on the Pi |
|---|---|
| See every helper and how its last run went | `sudo display-hub-helper list` |
| Run one now and see what it said | `sudo display-hub-helper run-now pi-status` |
| Read its log | `sudo display-hub-helper logs pi-status` (add `--follow` to keep watching; Ctrl+C stops) |
| Replace its program | `sudo display-hub-helper update pi-status --run <program>` |
| Remove it | `sudo display-hub-helper remove pi-status` |
| See every helper the hub knows, including computers | `sudo -u display-hub hubd helper list` |

`remove` stops the helper, cuts it off at the hub (its token stops working at once) and deletes its program, folder and token. Its pages keep their last figures until they go stale. To pause a helper instead: `sudo systemctl disable --now display-hub-helper@pi-status.timer`, and `enable --now` to carry on.

## Day to day

| To | Run on the Pi |
|---|---|
| See whether it's running | `systemctl status display-hub` |
| Read its log | `journalctl -u display-hub -f` (Ctrl+C to stop) |
| Check the setup | `sudo -u display-hub hubd check` |
| See the key fingerprint, to compare with the app: **Settings**, **General**, **Show key details** | `sudo -u display-hub hubd fingerprint` |
| List or cut off connected computers | `sudo -u display-hub hubd admin list`, then `sudo -u display-hub hubd admin revoke <id>` |
| Check on helpers | `sudo display-hub-helper list` (see [Helpers on the Pi](#helpers-on-the-pi)) |
| Let a Display firmware maker's computer upload Display firmware files, without the app | `sudo -u display-hub hubd pair-publisher` (see [Display firmware files](#display-firmware-files)) |
| Restart | `sudo systemctl restart display-hub` |

## Display firmware files

Signed Display firmware updates reach displays through the hub ([firmware-updates.md](firmware-updates.md)). The hub keeps the Display firmware files it is given in `/var/lib/display-hub/firmware/`, readable by their owner only, each named by its SHA-256 (a checksum worked out from the file's contents). The service already may write there: it is inside its state folder, so the unit needs nothing extra.

- **Limits:** 3 files for each kind of display (a fourth replaces that kind's lowest version that isn't on offer), 256 MiB in all, and the hub refuses an upload that would leave less than 64 MiB free on the SD card.
- **Memory:** uploads and downloads stream through a 64 KiB buffer, so a 16 MiB file never sits in the hub's memory, and the service's `MemoryMax=256M` is plenty. Data written passes through the kernel's page cache, which counts towards that limit but is given back under pressure.
- **Who can add one:** the app, or a maker's `hub-firmware` tool connected as a *publisher*. To make a publisher code on the Pi: `sudo -u display-hub hubd pair-publisher`, with `--host <address>` if the maker's computer can't find the Pi's `.local` name. It works once, within 10 minutes, and the publisher can only add and list Display firmware files. Remove publishers in the app under **Settings**, **Advanced**.
- **Nothing installs by itself:** an update goes to a display only when you choose **Update over Wi-Fi** on its card (or **Install another version…** in its menu), and the display checks the signature with its own keys before it writes anything.

## Backups

The hub's identity is what every display and computer trusts. If it's lost, each of them has to be set up again. So back it up, and keep the backup as safe as the Pi: **it contains the private key**.

```sh
sudo install -d -m 0700 -o display-hub -g display-hub /var/backups/display-hub
sudo -u display-hub hubd backup /var/backups/display-hub/$(date +%F)
```

This is safe while the hub runs. To keep a copy off the Pi:

```sh
sudo sh -c "umask 077; tar -C /var/backups/display-hub -czf $HOME/display-hub-backup.tgz $(date +%F)"
sudo chown "$USER" ~/display-hub-backup.tgz
```

`umask 077` makes the copy readable by you alone; a plain `sudo tar` would leave it readable by everyone on the Pi.

Then, from your computer:

```powershell
scp <user>@raspberrypi.local:display-hub-backup.tgz .
```

Store it somewhere private, then delete `~/display-hub-backup.tgz` on the Pi.

The installer also backs up automatically before every upgrade, into `/var/backups/display-hub/before-upgrade-<time>`.

### Restoring, for example onto a new SD card or a new Pi

1. Install as above (step 2, or step 3). This makes a new, empty hub.
2. Copy the backup over and unpack it: `tar -xzf display-hub-backup.tgz`.
3. Restore it:

   ```sh
   sudo systemctl stop display-hub
   sudo install -d -m 0700 -o display-hub -g display-hub /var/backups/display-hub
   sudo mv <date> /var/backups/display-hub/
   sudo chown -R display-hub:display-hub /var/backups/display-hub/<date>
   sudo -u display-hub hubd restore /var/backups/display-hub/<date> --replace
   sudo systemctl start display-hub
   ```

`--replace` moves the empty hub aside into `/var/lib/display-hub/replaced-<time>/` rather than deleting it.

Display firmware files aren't in the backup either: they are large, and can be uploaded again. After a restore, the hub forgets any Display firmware file that is missing.

Helpers on the Pi aren't in the backup. On a new SD card or Pi, set them up again with `display-hub-helper add`. The old ones are still listed by `sudo -u display-hub hubd helper list`; cut them off with `sudo -u display-hub hubd helper revoke <id>`. Displays and the app carry on as before, because the key is the same. If the Pi's address changed, they find it through the other addresses they know, or you can connect the app again.

## Upgrading

Run the new release's one line on the Pi, as in step 2 (the release notes show it). Or copy the new folder over, then run `sudo bash install.sh` in it again. Either way, the installer does the following:

1. Backs up the hub.
2. Replaces the programs and the units. Helpers you've set up keep running, and use the new versions from their next run.
3. Keeps your `hubd.toml`.
4. Restarts the service.

When a new hubd needs a newer database layout, it upgrades the database the first time it starts. Before it changes anything, it saves a copy of the database beside it, readable by the hub's user only, named after the old layout's version and the time in UTC: for example `/var/lib/display-hub/hub-before-upgrade-schema-2-2026-11-16T05-39-17Z.db`. The upgrade then runs as one step: if it fails, the database is left exactly as it was and the hub doesn't start; `journalctl -u display-hub` says why. Either way the copy is kept, and the hub never deletes it. Once the upgraded hub has run well for a while, you may delete it yourself.

**Upgrading from 0.1.1 to 0.2.0 changes the database this way, and it is one way:** hubd 0.1.1 can't read it afterwards. Upgrade the app to 0.2.0 too.

### Going back to an older version

If the upgrade changed the database, the old hubd refuses it rather than guess at it, so going back means restoring a backup from before the upgrade. **Everything done since that backup is lost:** pages added or changed, displays added (set them up again), computers and helpers connected, and Display firmware files uploaded. Anything you removed or cut off since then works again. A display that has newer Display firmware keeps it.

Going from 0.2.0 back to 0.1.1:

1. Before you start, see which backups there are: `sudo ls /var/backups/display-hub`. Note the `before-upgrade-<time>` folder made when you upgraded to 0.2.0. The times are in UTC.
2. Run the 0.1.1 release's one line on the Pi (its release notes show it). Before it replaces the programs, the installer makes **another** backup, of the upgraded database, which 0.1.1 can't read. So there are now two new folders to choose between, and you want **the older one**, from step 1. The installer may end with "the service didn't start", or may even report that the hub is running: either way, the old hub can't use the upgraded database yet, so go on to step 3. (`hubd check` can say "ok" about a database too new for it.)
3. Check the programs are now the old ones: `hubd --version` must say `hubd 0.1.1`. **If it doesn't, stop here** and don't restore: a 0.2.0 hubd would upgrade the backup again. Run the 0.1.1 line again and read what it says.
4. Restore the older backup and start the hub:

   ```sh
   sudo systemctl stop display-hub
   sudo -u display-hub hubd restore /var/backups/display-hub/before-upgrade-<time> --replace
   sudo systemctl start display-hub
   ```

5. Check that `systemctl status display-hub` says it is running, then open the app. You don't have to put the 0.1.1 app back on your computer: the 0.2.0 app works with a 0.1.1 hub, but custom layouts, **Rename…** and a reinstalled display keeping its place need hub 0.2.0. To keep the app and hub at the same version, download the 0.1.1 app from the releases page, as in [Installing Display Hub](install.md#1-download).

Going back has been tried with the hub on another computer, not yet on a Pi.

## Removing

```sh
sudo bash /usr/local/share/display-hub/install.sh --uninstall
```

If that file is missing (installs from before the installer kept a copy), download the same release's tarball, or use the folder you installed from, unpack it and run `sudo bash display-hub-pi/install.sh --uninstall` from there.

This stops and removes the service, the programs, the helper tools and the installer's own copy. It keeps `/var/lib/display-hub` (the identity and data), `/etc/display-hub` and the backups. Delete those yourself only if you'll never use this hub again.

If `/etc/nftables.conf` includes the firewall rule, it keeps that file too, because the firewall would otherwise fail to load at the next boot. Take the `include` line out, then delete it with `sudo rm -r /usr/local/share/display-hub`.

It refuses while helpers are set up: remove each one first with `sudo display-hub-helper remove <name>`, which also cuts it off at the hub.

## On a real Pi

**Tried on a Raspberry Pi 5:**

- Installing, `hubd check`, connecting the app, a backup, a restart of the Pi (`sudo reboot`) and pulling its power while it ran, all with earlier versions.
- Upgrading from 0.1.1 to a test build of 0.2.0 with `install.sh`: it backed the hub up first; the key fingerprint, pages, displays and sign-ins stayed as they were; `hubd check` showed no problems, the clock included; the service ran without restarting; and the example helper's run succeeded.

**Not checked on a real Pi**, so worth a look on yours:

- `systemd-analyze security display-hub` reports about 1.0 ("OK"), and `systemd-analyze security display-hub-helper@pi-status` about 1.1 ("OK"), as they do in the test containers.
- The example helper (see [Try the example](#try-the-example)): `sudo cat /sys/class/thermal/thermal_zone0/temp` shows a number (the temperature in thousandths of a degree), so its page shows a real temperature rather than "No temperature sensor".
- Memory, with the service running: `systemctl status display-hub` shows its memory use, which should be well under the 256 MB limit, likely under 20 MB.
- Going back to an older version ([above](#going-back-to-an-older-version)).

The service can't make the system call it prefers for reading the clock's state, so it relies on systemd-timesyncd, which Raspberry Pi OS uses by default. If you've swapped in chrony or ntpd, the app shows the clock as "Not known". That's harmless.
