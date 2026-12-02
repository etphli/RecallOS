# Use a RecallOS profile in Breezer

Breezer can preview the latest RecallOS digest for one domain and attach the reviewed excerpt to a single chat message. The macOS bridge is off until you create a connection. It uses Breezer’s bundled native host and leaves the browser’s model tool registry in charge.

## Build with the native bridge

Apply [the Breezer source patch](../integrations/breezer/breezer.patch) to a separate Breezer checkout at `6c0c696acf1bc1201e5ee4a2cc458b204f3a0b3d`. The patch is for source builds. Your regular Breezer installation can continue to use the manual workflow below.

```bash
git apply --check /path/to/recallos/integrations/breezer/breezer.patch
git apply /path/to/recallos/integrations/breezer/breezer.patch
git add -N features/ai/host/recallos.mjs
./script/build_and_run.sh --build-only
```

Breezer’s packaging script includes only tracked or staged host resources. The `git add -N` marks the new module for inclusion without staging its contents.

## Connect and review

1. In RecallOS **AI & Access**, create a non-admin client named **Breezer**. Give it read access to one domain and set its write policy to **None**. Note the domain ID, such as `projects`.
2. Run the commands below in Bash. Set `APP` to the path of the patched app. Set `HUB` to an HTTPS origin or the HTTP loopback address of your hub or SSH tunnel. Paste the issued token when prompted.

```bash
APP="$PWD/build/helium-macos/build/src/out/Default/Breezer.app"
RESOURCES="$APP/Contents/Frameworks/Breezer Framework.framework/Versions/Current/Resources/breezer_ai"
HUB=http://127.0.0.1:8765
DOMAIN=projects

read -rsp 'Breezer client token: ' token
printf '\n'
printf '%s\n' "$token" |
  "$RESOURCES/runtime/node" "$RESOURCES/host/recallos.mjs" connect "$HUB" "$DOMAIN"
unset token
```

3. Open the profile button in Breezer’s assistant and choose **Preview RecallOS profile**. Breezer shows the hub origin, domain, and the digest’s title and summary, up to 6,000 characters. If the domain has no digest yet, create one through the RecallOS worker before trying again.
4. Review the text and choose **Attach to next message**. The composer shows a removable RecallOS chip. **Send** shares the displayed excerpt with the selected provider as reference data. Page sharing, research tabs, browser tools, and account tools are off for that turn. The excerpt clears from the draft when you send, leave the panel, or start a new chat. Breezer can save the chat and the provider’s reply under its usual history settings.

Breezer keeps the connection in macOS Keychain. On each preview, the host verifies the client’s grants and write policy through `GET /v1/access/me`, then reads `GET /v1/profile?domain=…`. You can see both reads in RecallOS’s access audit. A preview expires after 10 minutes and applies to the current connection. The bridge fetches only when you request a preview and strips credential-shaped values from the excerpt.

## Disconnect

Run the following command with the same `RESOURCES` value. Removing the Keychain entry stops new previews and invalidates previously attached drafts. Revoke the Breezer client in **AI & Access** to invalidate the token at the hub as well.

```bash
"$RESOURCES/runtime/node" "$RESOURCES/host/recallos.mjs" disconnect
```

## Manual sharing

Use the same one-domain, read-only client from an unpatched build. In Bash, show the domain digest locally, review it, and then paste only the text you choose into a Breezer message or its saved personal context field. Saving the text in personal context includes it in subsequent messages. Erase the field to remove Breezer’s saved copy.

```bash
HUB=http://127.0.0.1:8765
read -rsp 'Breezer client token: ' token
printf '\n'
printf 'Authorization: Bearer %s\n' "$token" |
  curl --fail --silent --show-error --header @- "$HUB/v1/profile?domain=projects" |
  jq -r '.nodes[0] | select(.) | .title, .summary'
unset token
```

## Verify with a disposable build

Run the integration check on macOS with Node.js 22 or later, a patched Breezer app, its source checkout, and a built `recallos-hub` binary.

```bash
node integrations/breezer/verify.mjs \
  /path/to/disposable/Breezer.app /path/to/breezer/source target/debug/recallos-hub
```

The check opens a disposable browser profile and starts a real hub with a new synthetic database and a fixture provider. It checks the native preview, approval, one-message delivery and disconnect. It creates and removes a synthetic connection in Keychain. If a RecallOS Keychain entry already exists, the check stops before touching it.
