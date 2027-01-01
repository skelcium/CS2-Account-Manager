# Builds dist\CS2-accounts.exe for other people: same app, without this PC's folder names and username in it.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
# The last matching rule wins, so the most general one comes first.
$env:CARGO_ENCODED_RUSTFLAGS = @("--remap-path-prefix=$env:USERPROFILE=home", "--remap-path-prefix=$cargoHome=cargo", "--remap-path-prefix=$root=app") -join [char]0x1f
# The same for the C code in aws-lc-sys. Only the user folder, as it mixes long and short (CARGO~1) names below that.
$env:CL = "/d1trimfile:$env:USERPROFILE\"
$env:CARGO_TARGET_DIR = "$root\target\dist"
Push-Location $root
try { cargo build --release --locked -q -p cs2-accounts-app --features custom-protocol } finally { Pop-Location }
if ($LASTEXITCODE) { throw 'build failed' }
$exe = "$root\target\dist\release\cs2-accounts-app.exe"
$text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($exe)).Replace("`0", '') # without zeros, UTF-16 text is found too
foreach ($private in $env:USERPROFILE, $env:USERPROFILE.Replace('\', '/'), $root, $root.Replace('\', '/')) {
    if ($text.IndexOf($private, [StringComparison]::OrdinalIgnoreCase) -ge 0) { throw "the app still contains $private" }
}
New-Item -ItemType Directory -Force "$root\dist" | Out-Null
Copy-Item $exe "$root\dist\CS2-accounts.exe"
Get-FileHash "$root\dist\CS2-accounts.exe" | Select-Object -ExpandProperty Hash
