$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $root

# Parse package version dynamically from Cargo.toml
$cargoToml = Get-Content -Path (Join-Path $root "Cargo.toml") -Raw
if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
    $version = $Matches[1]
} else {
    throw "Could not parse package version from Cargo.toml"
}

Write-Host "==> [1/4] Building FrameGuardia v$version release binary..."
cargo build --release --bin frameguardia
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$distDir = Join-Path $root "dist"
New-Item -ItemType Directory -Force -Path $distDir | Out-Null

# Only stop any local dist\frameguardia.exe instance (leave installed Program Files daemon untouched)
Get-Process -Name "frameguardia" -ErrorAction SilentlyContinue | Where-Object {
    $_.Path -and $_.Path.StartsWith($distDir, [System.StringComparison]::OrdinalIgnoreCase)
} | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300

$appOut = Join-Path $distDir "frameguardia.exe"
Copy-Item (Join-Path $root "target\release\frameguardia.exe") $appOut -Force

Write-Host "==> [2/4] Building FrameGuardia-Setup-$version.exe (embedding app binary)..."
cargo build --release --features installer --bin frameguardia-setup
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$setupOut = Join-Path $distDir "FrameGuardia-Setup-$version.exe"
Copy-Item (Join-Path $root "target\release\frameguardia-setup.exe") $setupOut -Force

Write-Host "==> [3/4] Packaging FrameGuardia-Portable-$version.zip..."
$portableZip = Join-Path $distDir "FrameGuardia-Portable-$version.zip"
if (Test-Path $portableZip) { Remove-Item $portableZip -Force }
$stageDir = Join-Path $distDir "_portable_stage"
if (Test-Path $stageDir) { Remove-Item $stageDir -Recurse -Force }
New-Item -ItemType Directory -Force -Path $stageDir | Out-Null
Copy-Item $appOut $stageDir -Force
foreach ($doc in @("LICENSE", "THIRD_PARTY_LICENSES.txt", "README.md")) {
    $p = Join-Path $root $doc
    if (Test-Path $p) { Copy-Item $p $stageDir -Force }
}
Compress-Archive -Path (Join-Path $stageDir "*") -DestinationPath $portableZip -CompressionLevel Optimal
Remove-Item $stageDir -Recurse -Force

Write-Host "==> [4/4] Generating SHA256SUMS.txt..."
$artifacts = @($appOut, $setupOut, $portableZip)
$shaLines = foreach ($f in $artifacts) {
    $h = (Get-FileHash -Path $f -Algorithm SHA256).Hash.ToLowerInvariant()
    "$h  $(Split-Path $f -Leaf)"
}
$shaFile = Join-Path $distDir "SHA256SUMS.txt"
Set-Content -Path $shaFile -Value ($shaLines -join "`r`n") -Encoding Ascii

Write-Host "==> Release build complete (v$version):"
Get-Item $appOut, $setupOut, $portableZip, $shaFile | ForEach-Object {
    $vi = $_.VersionInfo
    $pv = if ($vi.ProductVersion) { $vi.ProductVersion } else { "-" }
    Write-Host ("  {0,-38} | {1,7:N0} KB | Version: {2}" -f $_.Name, ($_.Length / 1KB), $pv)
}
