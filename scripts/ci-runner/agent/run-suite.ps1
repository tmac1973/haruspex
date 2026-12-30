<#
Run one test suite on the source tree in ~\.haruspex-test\src: the Windows agent's
suite runner (the Mac has run-suite.sh).

  unit      npm run check + test, cargo clippy + test (what CI runs)
  e2e-app   the real-app tests: build with stub sidecars, then drive it
            through tauri-driver and msedgedriver (needs you signed in)
  drive     the e2e build, then .remote-drive.ps1 from the tree: a script of
            scripts/drive.mjs runs against a real model (needs you signed in)
  sandbox   the Python sandbox's AppContainer tests, which need a desktop
            (docs/windows-python-sandbox.md; needs you signed in)
  live      npm run e2e:live    } added by plan/misc_futures phase 14
                                } part 3; until then it says so and fails
#>
param([string]$Suite = 'unit')
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $HOME '.haruspex-test\src')
$env:Path = (Join-Path $HOME '.cargo\bin') + ';' +
    [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' +
    [Environment]::GetEnvironmentVariable('Path', 'User')
$cache = Join-Path $HOME '.haruspex-test\cache'
New-Item -ItemType Directory -Force -Path $cache | Out-Null
# Outside the source tree, which is replaced on every run: keeps incremental
# builds across runs.
$env:CARGO_TARGET_DIR = Join-Path $cache 'target'
# One job per core ran out of memory (16 cores, 16 GB) linking the workspace's
# test programs: "The paging file is too small for this operation to complete".
$env:CARGO_BUILD_JOBS = '6'

function Run($label, [scriptblock]$cmd) {
    Write-Output "== $label"
    & $cmd
    if ($LASTEXITCODE -ne 0) { throw "$label failed (exit $LASTEXITCODE)" }
}

$rev = if (Test-Path '.remote-test-rev') { Get-Content '.remote-test-rev' } else { 'unknown revision' }
Write-Output "== $Suite on $env:COMPUTERNAME at $(Get-Date)"
Write-Output "== $rev - node $(node -v) - $(cargo --version)"

# npm ci only when the lockfile changed.
$hash = (Get-FileHash package-lock.json -Algorithm SHA256).Hash
$stamp = Join-Path $cache 'npm-lock.sha256'
if (-not (Test-Path node_modules) -or -not (Test-Path $stamp) -or (Get-Content $stamp) -ne $hash) {
    Run 'npm ci' { npm ci }
    Set-Content $stamp $hash
}

# tauri-build validates every externalBin path at compile time. Placeholders,
# as CI uses, unless real sidecars were fetched.
$target = (rustc --print host-tuple)
foreach ($d in 'node-modules', 'libs', 'sd-libs', 'media', 'espeak-ng-data\lang\placeholder') {
    New-Item -ItemType Directory -Force -Path "src-tauri\binaries\$d" | Out-Null
}
foreach ($name in 'llama-server', 'whisper-server', 'koko', 'pocket-tts', 'ruff', 'node', 'uv', 'sd-server', 'ffmpeg', 'ffprobe', 'melt') {
    $name = "haruspex-$name"
    $bin = "src-tauri\binaries\$name-$target.exe"
    if (-not (Test-Path $bin)) { Set-Content -Path $bin -Value '@echo off' }
}
foreach ($d in 'node-modules', 'libs', 'sd-libs', 'media', 'espeak-ng-data', 'espeak-ng-data\lang', 'espeak-ng-data\lang\placeholder') {
    Set-Content -Path "src-tauri\binaries\$d\.placeholder" -Value ''
}

function Npm-Script($name) {
    $scripts = (Get-Content package.json -Raw | ConvertFrom-Json).scripts
    if (-not $scripts.$name) { throw "npm script '$name' does not exist yet (plan/misc_futures phase 14)" }
    Run "npm run $name" { npm run $name }
}

# The e2e build, and the drivers that run it: tauri-driver, and an
# msedgedriver matching this machine's WebView2 (on PATH for scripts/drive.mjs,
# MSEDGEDRIVER for wdio).
function Use-TestBuild {
    if (-not (Get-Command tauri-driver -ErrorAction SilentlyContinue)) {
        Run 'install tauri-driver' { cargo install tauri-driver --locked }
    }
    if (-not (Get-Command msedgedriver-tool -ErrorAction SilentlyContinue)) {
        Run 'install msedgedriver-tool' { cargo install --git https://github.com/chippers/msedgedriver-tool --locked }
    }
    Run 'fetch msedgedriver' { msedgedriver-tool }
    $env:MSEDGEDRIVER = Join-Path (Get-Location) 'msedgedriver.exe'
    $env:Path = (Get-Location).Path + ';' + $env:Path
    # In the cache: the source tree is replaced on every run.
    $env:E2E_TARGET_DIR = Join-Path $cache 'target-e2e'
    Npm-Script 'e2e:app:build'
}

# The real uv, kept in the cache by version: the tree's is a placeholder.
function Get-Uv {
    $version = (Get-Content UV_VERSION).Trim()
    $uv = Join-Path $cache "uv-$version.exe"
    if (-not (Test-Path $uv)) {
        $zip = Join-Path $cache 'uv.zip'
        $unpacked = Join-Path $cache 'uv-unpacked'
        Write-Output "== fetch uv $version"
        Invoke-WebRequest -UseBasicParsing -OutFile $zip `
            "https://github.com/astral-sh/uv/releases/download/$version/uv-x86_64-pc-windows-msvc.zip"
        Remove-Item -Recurse -Force $unpacked -ErrorAction SilentlyContinue
        Expand-Archive $zip $unpacked
        Move-Item (Join-Path $unpacked 'uv.exe') $uv
        Remove-Item -Recurse -Force $unpacked, $zip
    }
    $uv
}

try {
    switch ($Suite) {
        'unit' {
            Run 'npm run check' { npm run check }
            Run 'npm run test' { npm run test }
            # --workspace: without it cargo tests the app alone, and leaves out the
            # crates, which hold most of the code that differs by system.
            Run 'cargo clippy' { cargo clippy --manifest-path src-tauri/Cargo.toml --workspace --all-targets -- -D warnings }
            Run 'cargo test' { cargo test --manifest-path src-tauri/Cargo.toml --workspace --no-fail-fast }
        }
        'e2e-app' {
            Use-TestBuild
            # remote-test.sh's E2E_SPEC: one spec file instead of all of them.
            if (Test-Path '.remote-test-spec') {
                $spec = (Get-Content '.remote-test-spec' -Raw).Trim()
                Run "npm run e2e:app ($spec)" { npm run e2e:app -- --spec "e2e/app/specs/$spec.e2e.mjs" }
            } else {
                Npm-Script 'e2e:app'
            }
        }
        'drive' {
            # scripts/drive.mjs against a real model: runs .remote-drive.ps1,
            # which remote-test.sh sends with the tree (see the README).
            if (-not (Test-Path '.remote-drive.ps1')) { throw 'drive: no .remote-drive.ps1 in the tree' }
            Use-TestBuild
            Run 'drive' { powershell -NoProfile -ExecutionPolicy Bypass -File .remote-drive.ps1 }
        }
        'sandbox' {
            # The app is the sandbox's helper, so the tests start a built one.
            if (-not (Test-Path 'build\index.html')) {
                New-Item -ItemType Directory -Force -Path build | Out-Null
                Set-Content 'build\index.html' '<html></html>'
            }
            Run 'cargo build' { cargo build --manifest-path src-tauri/Cargo.toml -p haruspex }
            $env:HARUSPEX_WINDOWS_SANDBOX_TESTS = '1'
            $env:HARUSPEX_APP_EXE = Join-Path $env:CARGO_TARGET_DIR 'debug\haruspex.exe'
            $env:HARUSPEX_TEST_UV = Get-Uv
            Run 'cargo test windows_tests' {
                cargo test --manifest-path src-tauri/Cargo.toml -p haruspex-services --lib windows_tests -- --test-threads=1 --nocapture
            }
        }
        'live' { Npm-Script 'e2e:live' }
        default { throw "unknown suite: $Suite (unit, e2e-app, drive, sandbox, live)" }
    }
    Write-Output "== $Suite passed"
    exit 0
} catch {
    Write-Output "!! $_"
    exit 1
}
