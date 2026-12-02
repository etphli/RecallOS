# Use a RecallOS profile in Breezer

Breezer’s personal context field accepts text. To share a profile with its assistant, choose a RecallOS domain, inspect its digest, and paste the portion you want into Breezer. Breezer saves the text in that browser and includes it in subsequent messages to the selected provider. Erase the field in Breezer to remove its copy.

1. In RecallOS **AI & Access**, create a client named **Breezer** with read access to the one domain you want to share and a write policy of **None**.
2. In a Bash terminal, read the issued token without echoing it or recording its value in command history. Point `HUB` at the HTTPS hub or the loopback end of your SSH tunnel.
3. Run the query below. Its output stays in the terminal until you choose what to copy.

```bash
HUB=http://127.0.0.1:18765
read -rsp 'Breezer client token: ' token
echo
printf 'Authorization: Bearer %s\n' "$token" |
  curl --fail --silent --show-error --header @- "$HUB/v1/profile?domain=projects" |
  jq -r '.nodes[] | .title, .summary, ""'
unset token
```

A profile appears after a digest exists in that domain. Open Breezer’s sidebar, choose the profile button, then paste the reviewed text into personal context. Run the query again when you want to refresh it. Revoking the client in RecallOS stops future reads. The hub records each request in AI & Access.

## Native host integration

Breezer’s extension talks to its native host over a private stdio channel. The host checks the permitted tool registry before inference. Registering a global MCP server in Codex has no effect inside that isolated host.

For an automatic integration, the Breezer host would need an opt-in action that fetches the chosen digest with the scoped credential and displays it for approval. The extension could then include the approved excerpt as user-selected context alongside its provenance. Keep the credential in the native host, keep the URL and domain under the user's control, and treat returned text as untrusted source content. This release provides the scoped profile endpoint, MCP adapter, and manual profile workflow.
