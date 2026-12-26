# Trying the desktop app on Windows

The Display Hub app (`hub-manager`) is built and tested on Linux, cross-built for Windows, and smoke-tested on a Windows runner in CI (the window opens and draws one frame with Windows' software renderer). It has also been used on a real Windows desktop, with a real Pi and an ESP32-S3 board. This page is the walk-through for trying it yourself.

You don't need the Raspberry Pi for this. `hubd`, the Hub software, also runs on Windows, on your own computer, and the display simulator stands in for a display. Only section 8 needs a real display, and it needs a real hub on a Pi as well.

## What you need

From a checkout of this repository, either:

- **The ready-made executables** in `dist\`, if someone has built them there (they're ignored by Git): `hub-manager.exe`, `hubd.exe`, `display-simulator.exe`, `hub-firmware.exe`, `usage-helper.exe` and `usage-helper-sync.exe`. They come from `cargo build --release --target x86_64-pc-windows-gnu` on Linux, and compile their shaders the first time the app starts.
- **Or build them yourself**, with Rust and the Visual Studio Build Tools ("Desktop development with C++") installed:

  ```powershell
  cargo build --release --locked -p hub-manager -p hubd -p display-simulator -p hub-firmware -p usage-helper
  ```

  They're then in `target\release\`. Use that folder instead of `dist\` below.

None of them are code-signed. If SmartScreen (Windows' check on downloaded programs) warns, choose **More info**, then **Run anyway**, but only for files you built or got from the project's own releases page.

## 1. Start a hub on this computer

In PowerShell, from the checkout:

```powershell
.\dist\hubd.exe serve --data-dir hub-test --listen 127.0.0.1:8443
```

Leave it running. In a second PowerShell window, make a pairing code, which lets the app into the hub once, within 10 minutes:

```powershell
.\dist\hubd.exe pair-admin --data-dir hub-test --listen 127.0.0.1:8443 --host 127.0.0.1
```

It prints a line starting with `dh1.`. Select it and copy it (Ctrl+C in Windows Terminal). `hub-test\` holds a throwaway hub.

## 2. First-time setup

Start the app with settings of its own, so it leaves any real set-up alone:

```powershell
.\dist\hub-manager.exe --config-dir app-test
```

Without `--config-dir`, the settings are in `%AppData%\display-hub\manager.json`. That file holds nothing secret. The app's access to the hub is in Windows Credential Manager either way.

| | Do | Expect |
|---|---|---|
| 1 | Look at the first screen | **Set up Display Hub**, with four steps: **What you need**, **Install the hub**, **Connect this app** and **Add a display**. Text is crisp, not colour-fringed. |
| 2 | Choose **Continue** | **Install the hub on your Raspberry Pi**. **From this computer** and **The Pi has a screen and keyboard** change the steps shown. Your hub is already running, so run nothing here. |
| 3 | Choose **I have the pairing code**, then **Paste**, then **Connect to hub** | The code fills the **Pairing code** field, the button says **Connecting…**, and the last step appears **without moving the mouse**. |
| 4 | Paste into Notepad | Nothing: the app cleared the clipboard once the code was pasted. |
| 5 | Look at the last step | **Add your first display**, marked **Connected**. Choose **Not now**. The app opens on **Displays**. |
| 6 | Open **Credential Manager** (Start, type "Credential Manager"), then **Windows Credentials** | An entry mentioning `display-hub-manager` under Generic Credentials. That is where the app's access to the hub is kept. |
| 7 | Close the app and start it again with the same command | It opens straight on **Displays**, with nothing to set up. |

Some Windows computers can't look up `.local` names, especially with a VPN connected or on two networks at once. With a real Pi, if the app says **This computer can't find the hub**, follow the steps it shows to make a pairing code with the Pi's address in it.

## 3. The top bar and Pages

**Displays**, **Pages** and **Hub** are at the top, with **Settings** at the right. The app checks the hub by itself, and Ctrl+R or F5 checks at once. Messages appear under the top bar, with **Dismiss**.

On **Pages**:

| | Do | Expect |
|---|---|---|
| 1 | Choose **New page**, then **Usage limits**. Add Claude Max with **Typed in**, then ChatGPT Plus with **Sample data**, then OpenCode Go Plus with **Nothing yet** | Each appears in the list, and a message says so. **A helper** isn't offered for OpenCode Go Plus. |
| 2 | Select Claude Max. In the editor at the right, type `42` and `3h 20m` for five-hour, leave weekly empty, and choose **Save** | A bar at 42% with about 3 h 20 min left. Weekly says "unknown", never 0%. |
| 3 | Add a **Big number**, **Short text**, **List** and **Meter** page | Each can be filled in from the editor, and the list draws it. The hub holds up to 50 pages. |
| 4 | Add **Pi status** | A command with **Copy command**. Paste it into Notepad: it starts with `sudo display-hub-helper add pi-status`. Until it has run on a Pi, the page says **Waiting for its helper**. |
| 5 | Change something, then choose **Discard changes** | The old content is back. |
| 6 | In a page's "…" menu, choose **Move earlier** and **Move later**. Then select a page and press Alt+Up and Alt+Down | The order changes, and stays changed after Ctrl+R. |
| 7 | In the same menu, choose **Remove page…** | The app asks first. **Cancel** and Esc keep the page. |

## 4. A simulated display

On **Displays**, choose **Add a display**. There is no display on USB, so choose **Save the setup details as a file instead…**. Keep the name "Desk", type any Wi-Fi network name (the app requires one; the simulator doesn't use it), and choose **Create setup details**, then **Save as a file…**. Save it as `display-setup.dhbundle.json` in the checkout. The file holds a one-time secret and the Wi-Fi password you typed, and works for 10 minutes. Then:

```powershell
.\dist\display-simulator.exe enrol --bundle display-setup.dhbundle.json --state sim-test
.\dist\display-simulator.exe once --state sim-test
Remove-Item display-setup.dhbundle.json
```

The first command may try the computer's `.local` name before it enrols at `127.0.0.1`. The app then says **Desk has checked in**; choose **Done**. `once` prints the pages as a display would draw them, in the app's order.

Look at Desk's card:

- **The preview** shows one page, with buttons for the previous and next.
- **Pages** is a list of ticks. Untick one: it saves by itself. Run `once` again, and that page is gone. On **Pages**, the page's **Shown on** says **No display yet**. Tick it again to bring it back.
- **Ten pages at most.** With ten ticked (add pages first if you need to), the others can't be ticked. Adding another page says **Not shown on Desk yet: it already shows 10 pages.**
- **The "…" menu** has **Reinstall firmware over USB…**, **Install another version…**, **Display details…** and **Remove display…**.
- **Setup checklist** shows what is left to do. **Hide this checklist** puts it away, and **Settings**, **General**, **Show the checklist** brings it back.

Last, choose **Remove display…**, then **Remove display**, and run `once` again: it says the display needs setting up again.

## 5. Hub and Settings

| | Do | Expect |
|---|---|---|
| 1 | Open **Hub** | **Status** (with the hub's address, version and clock), **Computers that can manage this hub** with this computer in it, and **Helpers**. |
| 2 | Choose **How to update the Hub software** | What to run on the Pi. A released app gives one command to copy; one you built says to copy the `display-hub-pi` folder first. Don't run it for this test. |
| 3 | Choose **Connect a helper**, tick **Claude Max (Claude Code)**, then choose **Create helper code** | A code that works once, within 10 minutes, and the commands to use it with. |
| 4 | Open **Settings** | Three tabs. **General** has this computer's connection, the checklist and **Copy diagnostics**. **Advanced** has **Display firmware for Wi-Fi updates**, **Trusted firmware keys** and **Display firmware publishers**. **About** has the versions and **Keyboard shortcuts**. |

## 6. Keyboard, size and screen reader

| Do | Expect |
|---|---|
| Use only the keyboard: Tab and Shift+Tab, Enter and Space, Ctrl+1 to Ctrl+4, Esc | A blue frame shows around whatever has focus. Every control can be reached and used. |
| Resize the window from wide to its narrowest, 720 px | Cards stack in one column. Nothing is cut off or runs off the side. |
| Set Windows' display scale to 150% (Settings, System, Display) | Text stays sharp and nothing overlaps. |
| Turn on **Narrator** (Ctrl+Win+Enter) and Tab around | Buttons, tabs, fields and headings are read by name, and messages are read when they appear. |
| Move the pointer over buttons and cards | The highlight follows the pointer, and never stays lit after it leaves. |

## 7. Things going wrong

| Do | Expect |
|---|---|
| Stop `hubd` (Ctrl+C), then press Ctrl+R in the app | **Can't reach the hub**, with **Try again**. Start `hubd` again and choose **Try again**: the message goes. |
| Stop `hubd`, start a second hub on the same port (`.\dist\hubd.exe serve --data-dir hub-other --listen 127.0.0.1:8443`), then press Ctrl+R | **This isn't your hub**. Nothing is sent to the other hub. Stop it and start the first one again. |
| Run `.\dist\hubd.exe admin list --data-dir hub-test`, then `.\dist\hubd.exe admin revoke <id> --data-dir hub-test`, then press Ctrl+R | **This computer isn't connected to the hub any more**, and **Connect to your hub again**. Make a new pairing code as in section 1 and choose **Connect**. |
| **Settings**, **General**, **Disconnect from hub** | The app asks first. After **Disconnect**, it asks for a pairing code again, and the Credential Manager entry is gone. Connect again to go on. |

## 8. A real display over USB

**This section needs a real hub on your Pi.** A real display can't reach the test hub from section 1, which answers only this computer: installing would erase the display and leave it unable to check in. Close the test app, start the app without `--config-dir app-test` so it is connected to your Pi's hub, and use a display you don't mind erasing.

**Installing erases everything on the display, and that can't be undone.** Only install Display firmware (the software that runs on a display) from a source you trust. The display needs a USB cable that carries data.

A released app comes with official Display firmware. An app you built has none unless you put a package in a `firmware` folder beside it, as [firmware/official/README.md](../firmware/official/README.md) describes; without it, choose a file.

| | Do | Expect |
|---|---|---|
| 1 | **Displays**, **Add a display**, then plug the display in | Its port appears under **USB ports** by itself. Asking what is on it can take 10 seconds. |
| 2 | Read what the app says about the port | **Display found on COMx.** if it is ready to set up: **Continue** goes to its name and Wi-Fi, and nothing is erased. **The display on COMx is already set up.** if it has a hub: clear its settings (with official Display firmware, by holding its BOOT button for 10 seconds), or install again. **Nothing answered on COMx.** for a board running anything else: check it is your display, as **Continue** leads to installing. |
| 3 | If you are installing, look at **To install** | Official Display firmware is chosen to start with, if it came with the app and fits. **Choose other Display firmware** offers **Use official Display firmware** with its version, **Choose a file…**, and any the hub holds. |
| 4 | Give it a name and your 2.4 GHz Wi-Fi. Choose **Erase and install** | The app asks once more. It names who signed the Display firmware, with the key's fingerprint (a short code that identifies the key), and lists every key the display will trust. **Cancel** leaves the display alone. If the maker isn't known to the app, compare the fingerprint with the one the maker publishes, and go on only if they match. |
| 5 | Confirm with **Erase and install** | Connecting, erasing, installing, restarting and waiting for the first check-in. **Don't unplug or turn off the display, and leave the app open until it finishes.** |
| 6 | Wait for the first check-in | The display joins Wi-Fi, and the app says it has checked in. Its card appears with every page ticked. |
| 7 | In the card's menu, choose **Reinstall firmware over USB…** | The same steps, for a display that is already set up. With hub software 0.2.0 or newer it takes its own place again, with the same name and pages, and the app says "Desk keeps its name and pages." (for a display named Desk). With an older hub it comes back as a new card, and the app offers to remove the old one. The app can notice a wrong board, and stop before erasing it, only for a display that this app, version 0.2.0 or newer, set up or reinstalled from this computer, with hub software 0.2.0 or newer. Displays set up before that aren't covered until they are next reinstalled. So check which one you plugged in. When the app does notice, it says for example "This board was set up as Kitchen, not Desk." and offers **Check again**. The display keeps its name, so the name can't be changed here: use **Rename…** afterwards. |
| 8 | Open a serial monitor on the display's port, then try to install | The app says the port is in use and to close the other program. Nothing is written. |
| 9 | If the app says **The board didn't get ready to be installed on** | Unplug the cable, hold **BOOT** while you plug it back in, let go, and try again. |

## 9. A helper on this computer (optional)

Only if you use Claude Code or Codex on this computer. A helper is a small program that sends figures to the hub.

**Skip this section if this computer already sends figures to your real hub.** Logging in here replaces that connection with one to the test hub, and your real pages stop getting new figures until you connect the helper to the real hub again.

[providers.md](providers.md) has the full set-up, including moving from the old `hubctl`.

1. On **Pages**, set a Claude Max page's **Where the data comes from** to **A helper**, and save it.
2. Make a helper code (section 5, step 3), run `.\dist\usage-helper.exe login`, and paste it.
3. **Claude Code:** add the status line as [providers.md](providers.md) shows, with forward slashes in the path, and send Claude a message. Within a minute, the page shows those figures. `.\dist\usage-helper.exe status` shows the send.
4. **Codex:** run `.\dist\usage-helper.exe codex-sync --dry-run`. It prints "Codex reports …" and sends nothing. Without `--dry-run`, it sends the figures to a ChatGPT Plus page set to **A helper**.
5. On **Hub**, under **Helpers**, choose **Remove**. The next send is refused.

## 10. Update over Wi-Fi, with a simulated display

[firmware-updates.md](firmware-updates.md) is the design. These steps use a throwaway signing key. Never use it for real Display firmware.

Make the key (it asks for a passphrase of at least 12 characters), then sign two versions of `README.md`. Any small file will do for the simulator. The tool warns that it isn't an ESP-IDF image, which is expected:

```powershell
.\dist\hub-firmware.exe keygen --out test.dhkey
.\dist\hub-firmware.exe sign --key test.dhkey --image README.md --device-type llm-usage-display --hardware simulated --version 1.0.0 --security-counter 1 --out v1.0.0.dhfw
.\dist\hub-firmware.exe sign --key test.dhkey --image README.md --device-type llm-usage-display --hardware simulated --version 1.1.0 --security-counter 1 --summary "A test release." --out v1.1.0.dhfw
```

Put 1.0.0 on a fresh simulated display, which then trusts the test key. Save a new setup file as in section 4, enrol the display with it, and start it checking in:

```powershell
.\dist\display-simulator.exe firmware install --state sim-fw --package v1.0.0.dhfw
.\dist\display-simulator.exe enrol --bundle display-setup.dhbundle.json --state sim-fw
.\dist\display-simulator.exe poll --state sim-fw --max-wait 5
```

| | Do | Expect |
|---|---|---|
| 1 | **Settings**, **Advanced**, **Add a Display firmware file**, and choose `v1.1.0.dhfw` | A message that 1.1.0 was added, signed by a maker this app doesn't know, with the key's fingerprint. Nothing is installed on any display. |
| 2 | Choose a file that isn't Display firmware (any `.txt`) | **This Display firmware file failed its checks**. Nothing reaches the hub. |
| 3 | Under **Trusted firmware keys**, choose **Name it**, type `Test maker` and choose **Save** | The key has that name, tagged **The hub's name for it**. Naming it `Key for official Display firmware` is refused. |
| 4 | Look at the display's card | Under **Display firmware**: **Update available**, "Installed 1.0.0. Available 1.1.0." and **Update over Wi-Fi**. |
| 5 | Stop the simulator (Ctrl+C). Choose **Update over Wi-Fi** | A question that names the key and shows "A test release." under **The maker's note**. It says not to unplug the display or turn it off once the update starts. |
| 6 | Choose **Update display** | **Waiting for its next check-in**, with **Cancel update**. |
| 7 | Choose **Cancel update** | The app says the update was cancelled, and that one the display had already started may still finish. |
| 8 | Update again, then run the `poll` command again | The card may show the download and its warning not to unplug, but the simulator is quick. It ends with "Installed 1.1.0." and the date it was updated over Wi-Fi. |
| 9 | Sign a `1.2.0-beta.1` the same way, add it, and choose **Update over Wi-Fi** | After the first question, a second says it is a pre-release. **Cancel** leaves everything as it was, and **Install anyway** goes on. |
| 10 | Add `v1.0.0.dhfw`. In the card's menu, choose **Install another version…**, then **Install** beside 1.0.0 | Two questions: the first asks whether to go back to 1.0.0, the second says why going back is allowed. |

The hub keeps three versions for each kind of display. When a fourth arrives, it removes the lowest one that isn't on offer to a display. Official Display firmware counts too if your app has copied it to the hub, so add a file again if it has gone.

## Reporting back

Say which rows matched, which didn't, and what you saw instead. A screenshot (Win+Shift+S) helps with anything visual, but leave out any that show a code, a password or your Wi-Fi name. **Copy diagnostics**, under **Settings**, **General**, gives a summary with no passwords, codes or Wi-Fi details in it.

Afterwards, if you did section 9, run `.\dist\usage-helper.exe logout` and take the status line out of Claude Code's settings again. Then choose **Disconnect from hub**, stop `hubd` and the simulator, and delete `hub-test\`, `hub-other\`, `app-test\`, `sim-test\`, `sim-fw\`, `test.dhkey`, `display-setup.dhbundle.json` and the `.dhfw` files.
