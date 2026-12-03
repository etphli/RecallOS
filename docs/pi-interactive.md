# School Microsoft on the Pi

Use this optional workspace when your school permits Outlook or OneNote in Chromium on the Pi. Sign in and complete MFA directly in Microsoft’s browser prompts. Chromium can reuse the session across workspace restarts until your school requires sign-in again. A session runs only while you keep the SSH command open.

## Install once

On Debian or Raspberry Pi OS Bookworm or later, have an administrator install the dependencies:

```sh
sudo apt-get install python3 gocryptfs fuse3 chromium xvfb x11-utils openbox x11vnc websockify novnc
```

To read scanned printouts, install the optional OCR tools on the Pi:

```sh
sudo apt-get install poppler-utils tesseract-ocr tesseract-ocr-eng
```

SSH to the Pi as the non-root user who will operate Chromium. Run `./pi-interactive/install.sh` from the extracted ARM archive or `./workers/pi-interactive/install.sh` from the checkout. This installs the workspace for that Linux user. The account needs a normal systemd user session over SSH and permission to use local SSH forwarding. Use a trusted, private Pi account with no other people using the same UID.

Chromium’s profile, cache and downloads live under a passphrase-protected gocryptfs mount. Temporary browser files use the systemd user runtime directory in memory. Disable disk-backed swap or use encrypted swap to protect the browser’s memory at rest. Back up the `vault` directory when locked. Store the passphrase and recovery key separately from the Pi.

## Sign in or renew access

1. In Terminal or PowerShell on your computer, replace `PI_USER` and `PI_TAILSCALE_HOST` with your SSH username and the Pi’s Tailscale name or IP address. Keep the terminal open.

   ```sh
   ssh -t -o ExitOnForwardFailure=yes -o ServerAliveInterval=15 -o ServerAliveCountMax=3 -L 127.0.0.1:16081:127.0.0.1:16081 PI_USER@PI_TAILSCALE_HOST '~/.local/bin/recallos-pi-interactive open'
   ```

2. On the first launch, create the vault passphrase at the gocryptfs prompt, save the recovery key privately, then unlock. For later sessions, enter the existing passphrase. Open [the workspace viewer](http://127.0.0.1:16081/vnc.html) after SSH prints that it is ready. Click **Connect** and enter the one-session viewer code shown in that terminal.
3. Choose Outlook or OneNote in the Pi browser and complete sign-in or MFA. Use the same SSH command if Microsoft asks you to sign in again.
4. Close the viewer and press Ctrl+C in the SSH terminal to stop Chromium and lock the vault. If the SSH process was forcibly killed, use `~/.local/bin/recallos-pi-interactive lock` on the Pi to recover. The command reports an error if it cannot unmount. Check `systemctl --user status recallos-pi-interactive` for service state.

If school policy blocks browser sign-in, downloading, or printing, use the school’s approved access and export process.

The viewer and VNC server listen on Pi loopback only. SSH carries the traffic across Tailscale. Close the viewer tab when you close the tunnel.

## Import an approved export

In Outlook for the web, open a message and choose **More actions → Download** if the option is available. Use the EML output, or a calendar ICS file your school permits you to download. The connector reads EML and ICS. [Outlook export instructions](https://support.microsoft.com/en-us/outlook/mail/save-an-outlook-message-as-a-eml-file-a-pdf-file-or-as-a-draft)

In OneNote for the web, select the page and use **File → Print** if available. In Chromium’s print preview, choose **Save to PDF** and save to the workspace’s Downloads folder. The connector reads PDF, PNG, JPEG, DOCX, Markdown, plain text and HTML exports. [OneNote export instructions](https://support.microsoft.com/en-us/onenote/onenote-for-web-help-and-learning/export-notes-as-a-pdf-in-onenote-for-the-web)

A text-only PDF uses its selectable text. When a PDF has both selectable text and images, the worker keeps the selectable text and runs OCR on pages with images, including screenshots next to selectable text on the same page. If OCR tools are unavailable or OCR exceeds its limits, the worker can still import the selectable text.

If a run cannot check the images, the terminal and connector run details report a partial import with guidance. When you retry the exact same PDF, RecallOS keeps the text from an earlier successful OCR run. If the file fingerprint confirms the PDF has changed, the new import replaces the old text for that import ID. Older imports have no fingerprint, so RecallOS keeps their existing text until you reimport with working OCR.

For a PDF with no selectable text or a selected PNG or JPEG, the worker requires OCR to import it. The worker recognizes English text on the Pi and sends the extracted text to the configured hub. The scan and intermediate images stay on the Pi.

For mixed PDFs, OCR checks the first eight pages and the worker extracts selectable text from the whole document. PDFs that require OCR must have at most eight pages. The worker renders PDF pages with a 2400-pixel longest side. PNG and JPEG inputs can have up to 16 megapixels and 8192 pixels on each side. OCR has a one-minute limit per file. The worker saves up to 128 KiB of text per import. When an import requires OCR and a tool is missing, the terminal prints installation guidance. If a scan exceeds a limit, split or resize it. If OCR finds no text, try a clearer scan or a searchable export.

Use the workspace Downloads directory printed by SSH. Its full path ends in `pi-interactive/unlocked/browser/Downloads`. Wait for the download to finish. Keep the original SSH window open and open a second SSH shell as the same Pi user.

Prepare a config using [the connector worker settings](connectors.md#run-one-source). Give the hub token only the intended domain and `auto_with_undo`. Put it in a mode-0600 file readable by the SSH user. The ARM hub installer puts the connector worker under `/usr/local/lib/recallos`. The import command can also use a copy on the Pi user’s `PATH`.

```sh
umask 077
mkdir -p "$HOME/.config/recallos"
cat > "$HOME/.config/recallos/school-notes.json" <<EOF
{
  "hub": "http://127.0.0.1:8765",
  "hub_token_file": "$HOME/.config/recallos/school-hub-token",
  "domain": "school",
  "device": "school-account-1",
  "state_dir": "$HOME/.local/share/recallos/pi-interactive/unlocked/notes-state",
  "source": {
    "type": "onenote_export",
    "import_id": "maths-section-page-1"
  }
}
EOF
~/.local/bin/recallos-pi-interactive import "$HOME/.config/recallos/school-notes.json" 'Maths notes.pdf'
```

The import command supplies `source.path`, copies only the selected file to a private temporary directory inside the vault, and invokes the existing worker with `--once`. It removes the temporary copy afterward. Use a distinct state directory for each config. Choose a stable OneNote import ID and use it again when refreshing that same page. For Outlook, use `"type": "outlook_export"` and a separate config. Outlook uses the upstream message or calendar event ID when available.

Each input is limited to 20 MiB. The original file remains in the encrypted Downloads folder. Imported records follow the hub’s storage and retention settings. The browser does not poll Microsoft or import files on its own. If your tenant approves Microsoft Graph, the [delegated Graph connectors](connectors.md#school-microsoft) support scheduled sync.

## Desktop Connectors contract

Choose **Sign in to School Outlook** or **Sign in to School OneNote**. Enter the Pi’s Tailscale host and SSH username, or an SSH alias that supplies both. **Start Pi session** opens a terminal for SSH and the vault prompt. **Copy SSH command** gives you the same command for your own terminal. The first launch asks you to create a vault passphrase. Keep the terminal open.

RecallOS opens the viewer as soon as the workspace is ready. Enter the temporary code printed in Terminal, then complete sign-in in the Pi browser. Use **Open Pi viewer** to reopen it manually. If local port 16081 is busy, choose a different local port. The Pi port stays 16081.

Use the same action for expired Microsoft access. Opening the viewer and completing sign-in are separate user actions. Hub connector health reports the result of the last import or Graph request. Microsoft web sign-in happens in the isolated browser and has no hub status or credentials API.

## Packaging and verification

Include `workers/pi-interactive/` as `pi-interactive/` in each ARM archive and include this guide and `docs/connectors.md` under `docs/`. Keep the root hub installer separate so installing the hub leaves this workspace opt-in.

Run the fixture tests from a checkout with an existing or freshly built connector worker.

```sh
cargo build -p recallos-pi-browser-bridge -p recallos-hub
RECALLOS_TEST_WORKER="$PWD/target/debug/recallos-pi-browser-bridge" \
  RECALLOS_TEST_HUB="$PWD/target/debug/recallos-hub" \
  python3 -B -m unittest discover -s workers/pi-interactive/tests -v
cargo test -p recallos-connectors -p recallos-pi-browser-bridge
```

With the optional OCR tools installed, the tests check that a disposable hub can find text from scanned printouts, PDFs with both selectable text and images, and PNG and JPEG files. They also test retries with missing tools, including replacing a PDF under the same import ID.

On a disposable Debian/Pi account, run the installer twice. Open the viewer through the SSH tunnel and connect with the temporary code. Confirm `ss -ltn` shows ports `15901` and `16081` on `127.0.0.1`. Leave a synthetic Markdown file in the workspace Downloads directory and import it into a test hub. Confirm its text appears in the selected domain. Press Ctrl+C, confirm the two listeners are gone and `findmnt --mountpoint "$HOME/.local/share/recallos/pi-interactive/unlocked"` returns no mount. Reopen and check that the fixture file is still there and that a fresh viewer code is required.
