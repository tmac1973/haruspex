#!/usr/bin/env bash
# Prepares Azure Artifact Signing on a GitHub Actions Windows runner, for the
# release workflow's "Set up Windows signing" step.
#
# It fetches Microsoft's signing client (the dlib signtool loads), writes its
# metadata.json, and writes a Tauri config whose bundle.windows.signCommand
# runs scripts/windows-sign.ps1. It then exports, through $GITHUB_ENV:
#   HARUSPEX_SIGNTOOL, HARUSPEX_SIGN_DLIB, HARUSPEX_SIGN_METADATA  for windows-sign.ps1
#   WINDOWS_SIGN_CONFIG  for `tauri build --config`
# and sets the step output enabled=true.
#
# Reads AZURE_CLIENT_SECRET (only to see whether signing is configured),
# AZURE_SIGNING_ENDPOINT, AZURE_SIGNING_ACCOUNT and AZURE_SIGNING_PROFILE.
# The dlib itself signs in with AZURE_TENANT_ID, AZURE_CLIENT_ID and
# AZURE_CLIENT_SECRET, which the build step sets.
#
# Without AZURE_CLIENT_SECRET (a fork) it warns and exits 0: the build is
# unsigned, as before.
set -euo pipefail

# Microsoft.ArtifactSigning.Client from nuget.org. Pinned and checked, since
# it runs with the signing credentials.
CLIENT_VERSION=1.0.151
CLIENT_SHA256=35375a4bc4e1102da729fc3d8d9925f774c3baae6b8b7ff6398d948ca9ab0d8a

if [ -z "${AZURE_CLIENT_SECRET:-}" ]; then
    echo "::warning::AZURE_CLIENT_SECRET is not set; this Windows build is not signed."
    exit 0
fi
for name in AZURE_SIGNING_ENDPOINT AZURE_SIGNING_ACCOUNT AZURE_SIGNING_PROFILE; do
    if [ -z "${!name:-}" ]; then
        echo "::error::$name is not set."
        exit 1
    fi
done
if ! [[ "$AZURE_SIGNING_ENDPOINT" =~ ^https://[a-z0-9]+\.codesigning\.azure\.net/?$ ]]; then
    echo "::error::AZURE_SIGNING_ENDPOINT is not an Artifact Signing endpoint (https://<region>.codesigning.azure.net)."
    exit 1
fi

root="$(cd "$(dirname "$0")/.." && pwd)"
dir="${RUNNER_TEMP:?}/artifact-signing"
mkdir -p "$dir"

curl -fsSL -o "$dir/client.nupkg" \
    "https://api.nuget.org/v3-flatcontainer/microsoft.artifactsigning.client/$CLIENT_VERSION/microsoft.artifactsigning.client.$CLIENT_VERSION.nupkg"
echo "$CLIENT_SHA256  $dir/client.nupkg" | sha256sum -c -
rm -rf "$dir/client"
mkdir -p "$dir/client"
# Windows' own bsdtar reads zip; Git Bash's GNU tar doesn't, and the runner's
# Git Bash has no unzip.
/c/Windows/System32/tar.exe -xf "$(cygpath -w "$dir/client.nupkg")" \
    -C "$(cygpath -w "$dir/client")" bin/x64

# The newest SDK's x64 signtool, to match the x64 dlib.
signtool=$(ls -d "/c/Program Files (x86)/Windows Kits/10/bin/"10.*/x64/signtool.exe 2>/dev/null \
    | sort -V | tail -1 || true)
if [ -z "$signtool" ]; then
    echo "::error::No x64 signtool.exe in the Windows SDK."
    exit 1
fi
echo "Using $signtool"

metadata="$(cygpath -w "$dir/metadata.json")"
config="$(cygpath -w "$dir/tauri-signing.json")"
script="$(cygpath -w "$root/scripts/windows-sign.ps1")"

# metadata.json allows only the environment credential: DefaultAzureCredential's
# managed identity probe would otherwise wait on a runner that has none.
# Written by node so the values are JSON-escaped.
node -e '
    const fs = require("fs");
    const [metadata, config, script] = process.argv.slice(1);
    const env = process.env;
    fs.writeFileSync(metadata, JSON.stringify({
        Endpoint: env.AZURE_SIGNING_ENDPOINT,
        CodeSigningAccountName: env.AZURE_SIGNING_ACCOUNT,
        CertificateProfileName: env.AZURE_SIGNING_PROFILE,
        ExcludeCredentials: [
            "ManagedIdentityCredential",
            "WorkloadIdentityCredential",
            "SharedTokenCacheCredential",
            "VisualStudioCredential",
            "VisualStudioCodeCredential",
            "AzureCliCredential",
            "AzurePowerShellCredential",
            "AzureDeveloperCliCredential",
            "InteractiveBrowserCredential"
        ]
    }, null, 2));
    // Tauri runs signCommand for each file, with %1 its path.
    fs.writeFileSync(config, JSON.stringify({
        bundle: { windows: { signCommand: {
            cmd: "pwsh",
            args: ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
                "-File", script, "%1"]
        } } }
    }, null, 2));
' "$metadata" "$config" "$script"

{
    echo "HARUSPEX_SIGNTOOL=$(cygpath -w "$signtool")"
    echo "HARUSPEX_SIGN_DLIB=$(cygpath -w "$dir/client/bin/x64/Azure.CodeSigning.Dlib.dll")"
    echo "HARUSPEX_SIGN_METADATA=$metadata"
    echo "WINDOWS_SIGN_CONFIG=$config"
} >> "${GITHUB_ENV:?}"
echo "enabled=true" >> "${GITHUB_OUTPUT:?}"
