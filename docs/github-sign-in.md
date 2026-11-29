# Sign in to GitHub's hosted MCP server

Settings → MCP servers → Add from the catalog → **GitHub (sign in)** connects
GitHub's hosted MCP server (`https://api.githubcopilot.com/mcp/`) with a
browser sign-in instead of a personal access token.

## Why Haruspex has its own GitHub app

GitHub's authorization server (`https://github.com/login/oauth`) neither
registers apps itself (no dynamic client registration) nor fetches client ID
metadata documents, so the generic sign-in in
`src-tauri/src/integrations/mcp/oauth.rs` has no client to sign in as. Haruspex
has a GitHub **OAuth App** ("Haruspex", owned by tmac1973) and signs in as it,
matched by the authorization server's `issuer` (`built_in_client`).

- Callback URL: `http://127.0.0.1/callback`. GitHub accepts any loopback port
  at sign-in, so each sign-in listens on a random one.
- **Expire user access tokens** is on, so GitHub issues refresh tokens and the
  sign-in renews itself.
- Scopes: `repo`, `read:org`, `read:user`, not the ten the server lists.
  `repo` is the only scope GitHub has for private repositories, and it allows
  writing; the catalog entry turns on only read-only tools.
- GitHub has no RFC 7009 revocation endpoint, so **Sign out** forgets the
  tokens here and the card says to remove Haruspex under GitHub Settings →
  Applications → Authorized OAuth Apps.
- An organisation that restricts third-party apps must approve Haruspex before
  its repositories appear.

## The client

`build.rs` compiles it in from `src-tauri/github-oauth.json`, the same shape as
Google's (`docs/google-sign-in.md`):

```json
{
	"clientId": "Ov23…",
	"clientSecret": "…"
}
```

The file is gitignored. A build without it has no built-in GitHub app, and
GitHub's hosted server asks for the user's own app instead (Your own app on
the card).

Release CI writes the file from the `HARUSPEX_GITHUB_OAUTH_JSON` repository
secret (`.github/workflows/release.yml`); a secret's name can't start with
`GITHUB_`. Only the client ID is stored with a sign-in; the secret is always
the build's, so rotating it in a release needs no new sign-in.

## Testing it

`HARUSPEX_LIVE_MCP_URL=https://api.githubcopilot.com/mcp/ cargo test --lib --
--ignored --exact --nocapture integrations::mcp::oauth::tests::live_full_sign_in`
opens the browser, signs in, lists the tools (add
`HARUSPEX_LIVE_MCP_ALL_TOOLS=1` for all of them), refreshes, and signs out.
