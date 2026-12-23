$ErrorActionPreference = "Stop"
$root = "d:\Frame Guard"
Set-Location $root

Write-Host "==> [1/3] Building FrameGuard v0.2.0 release app..."
cargo build --release --bin frameguard
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

New-Item -ItemType Directory -Force -Path "$root\dist" | Out-Null
# Only stop any local dist\frameguard.exe instance (leave installed Program Files daemon untouched)
Get-Process -Name "frameguard" -ErrorAction SilentlyContinue | Where-Object {
    $_.Path -and $_.Path.StartsWith("$root\dist", [System.StringComparison]::OrdinalIgnoreCase)
} | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300
Copy-Item "$root\target\release\frameguard.exe" "$root\dist\frameguard.exe" -Force

Write-Host "==> [2/3] Building FrameGuard-Setup-0.2.0.exe (embedding app binary)..."
cargo build --release --features installer --bin frameguard-setup
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$setupOut = "$root\dist\FrameGuard-Setup-0.2.0.exe"
Copy-Item "$root\target\release\frameguard-setup.exe" $setupOut -Force

Write-Host "==> [3/3] Build complete!"
Get-Item "$root\dist\frameguard.exe", $setupOut | ForEach-Object {
    $vi = $_.VersionInfo
    Write-Host ("  {0,-34} | {1,7:N0} KB | ProductVersion: {2} | Description: {3}" -f $_.Name, ($_.Length / 1KB), $vi.ProductVersion, $vi.FileDescription)
}
