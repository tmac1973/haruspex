# Windows code signing

Release builds of the Windows installers are signed with Azure Artifact
Signing, under the name on its certificate profile (Timothy MacDonald). The
key never leaves Azure. The release workflow's "Set up Windows signing" step
(`scripts/windows-signing-setup.sh`) fetches Microsoft's signing client and
writes a Tauri `bundle.windows.signCommand`, and Tauri then runs
`scripts/windows-sign.ps1` on every file it signs: the app, its sidecars, the
`.exe` and `.dll` resources (llama.cpp's, sd-server's and the media bundle's
libraries), NSIS's plugins and uninstaller, and both installers. Files that
already carry a valid signature, such as node and Microsoft's runtime DLLs,
keep it. "Check Windows signatures" then fails the build if anything in the
installers is unsigned.

Without `AZURE_CLIENT_SECRET` (a fork, or a lapsed setup) the Windows build
is unsigned and the run warns.

## What lives in Azure

All of it is in the Azure account that signs in with the Apple developer
email, in its own tenant ("Default Directory").

| Thing                    | Name                                                                                               |
| ------------------------ | -------------------------------------------------------------------------------------------------- |
| Subscription             | Pay-As-You-Go ("Azure subscription 1")                                                             |
| Resource group           | `haruspex-signing`                                                                                 |
| Artifact Signing account | `haruspexsign`, East US, Basic ($9.99 a month, 5,000 signatures)                                   |
| Identity validation      | Individual, Public                                                                                 |
| Certificate profile      | `haruspex-public`, Public Trust                                                                    |
| App registration         | `haruspex-ci-signing`, with the Artifact Signing Certificate Profile Signer role on `haruspexsign` |

A release signs about a hundred files, well inside the Basic quota.

## Repository secrets

| Secret                   | Value                                           |
| ------------------------ | ----------------------------------------------- |
| `AZURE_TENANT_ID`        | the tenant's Directory (tenant) ID              |
| `AZURE_CLIENT_ID`        | `haruspex-ci-signing`'s Application (client) ID |
| `AZURE_CLIENT_SECRET`    | a client secret of `haruspex-ci-signing`        |
| `AZURE_SIGNING_ENDPOINT` | `https://eus.codesigning.azure.net`             |
| `AZURE_SIGNING_ACCOUNT`  | `haruspexsign`                                  |
| `AZURE_SIGNING_PROFILE`  | `haruspex-public`                               |

## Things that expire

- **The client secret**, at most 24 months after it was made. Make a new one
  under Microsoft Entra ID → App registrations → `haruspex-ci-signing` →
  Certificates & secrets, put it in `AZURE_CLIENT_SECRET`, then delete the
  old one.
- **The identity validation.** Azure emails a reminder 60 days before it
  expires; renew it under `haruspexsign` → Identity validations. Signing
  stops when it lapses.

The certificates themselves last three days and Azure renews them on its
own. Every signature carries a timestamp from Microsoft's timestamp server,
so a signed release stays valid after the certificate that signed it
expires.

## Updating the signing client

`scripts/windows-signing-setup.sh` pins `Microsoft.ArtifactSigning.Client`
from nuget.org by version and SHA-256. To move it, download the new
`.nupkg`, take its `sha256sum`, and change both lines. The client needs the
.NET runtime its README names; the workflow installs .NET 10.

## When signing fails

- **403 Forbidden**: the endpoint's region doesn't match the account's, or
  `haruspex-ci-signing` lacks the signer role on `haruspexsign`.
- **Authentication errors**: the client secret has expired or the tenant or
  client ID is wrong.
- **A file left unsigned**: Tauri signs only files named `.exe` or `.dll`, in
  lower case. A resource with another extension that Windows loads as code
  needs signing in the setup step.
