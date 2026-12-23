$ErrorActionPreference = "Stop"
$root = "d:\Frame Guard"
Set-Location $root

Write-Host "==> [1/3] Building FrameGuardia v0.3.0 (Beta) release app..."
cargo build --release --bin frameguardia
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

New-Item -ItemType Directory -Force -Path "$root\dist" | Out-Null
# Only stop any local dist\frameguardia.exe instance (leave installed Program Files daemon untouched)
Get-Process -Name "frameguardia" -ErrorAction SilentlyContinue | Where-Object {
    $_.Path -and $_.Path.StartsWith("$root\dist", [System.StringComparison]::OrdinalIgnoreCase)
} | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300
Copy-Item "$root\target\release\frameguardia.exe" "$root\dist\frameguardia.exe" -Force

Write-Host "==> [2/3] Building FrameGuardia-Setup-0.3.0-beta.exe (embedding app binary)..."
cargo build --release --features installer --bin frameguardia-setup
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$setupOut = "$root\dist\FrameGuardia-Setup-0.3.0-beta.exe"
Copy-Item "$root\target\release\frameguardia-setup.exe" $setupOut -Force

Write-Host "==> [3/3] Build complete!"
Get-Item "$root\dist\frameguardia.exe", $setupOut | ForEach-Object {
    $vi = $_.VersionInfo
    Write-Host ("  {0,-38} | {1,7:N0} KB | ProductVersion: {2} | Description: {3}" -f $_.Name, ($_.Length / 1KB), $vi.ProductVersion, $vi.FileDescription)
}
