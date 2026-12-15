# Signs one Windows file with Azure Artifact Signing. Tauri runs this as its
# bundle.windows.signCommand for every file it signs: the app, its sidecars,
# the .exe and .dll resources, NSIS's plugins and uninstaller, and the
# installers themselves.
#
# The release workflow's "Set up Windows signing" step sets these:
#   HARUSPEX_SIGNTOOL       signtool.exe from the Windows SDK
#   HARUSPEX_SIGN_DLIB      Azure.CodeSigning.Dlib.dll (Microsoft.ArtifactSigning.Client)
#   HARUSPEX_SIGN_METADATA  metadata.json: endpoint, account and certificate profile
# and the dlib signs in with AZURE_TENANT_ID, AZURE_CLIENT_ID and
# AZURE_CLIENT_SECRET.
#
# A signature is a network round trip to Azure and to the timestamp server,
# and one failure fails the whole release build, so each file gets a few tries.
param([Parameter(Mandatory = $true)][string]$Path)

$ErrorActionPreference = 'Stop'

foreach ($name in 'HARUSPEX_SIGNTOOL', 'HARUSPEX_SIGN_DLIB', 'HARUSPEX_SIGN_METADATA') {
    if (-not [Environment]::GetEnvironmentVariable($name)) {
        Write-Error "$name is not set"
        exit 1
    }
}

$arguments = @(
    'sign', '/v', '/fd', 'SHA256',
    '/tr', 'http://timestamp.acs.microsoft.com', '/td', 'SHA256',
    '/dlib', $env:HARUSPEX_SIGN_DLIB,
    '/dmdf', $env:HARUSPEX_SIGN_METADATA,
    $Path
)

$attempts = 4
for ($attempt = 1; $attempt -le $attempts; $attempt++) {
    & $env:HARUSPEX_SIGNTOOL @arguments
    if ($LASTEXITCODE -eq 0) {
        exit 0
    }
    if ($attempt -lt $attempts) {
        $wait = 5 * $attempt
        Write-Warning "signtool failed on $Path (exit $LASTEXITCODE, try $attempt of $attempts); retrying in $wait s"
        Start-Sleep -Seconds $wait
    }
}

Write-Error "signtool failed on $Path after $attempts tries"
exit 1
