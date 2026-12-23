$ErrorActionPreference = "Stop"
$root = "d:\Frame Guard"
Set-Location $root

Write-Host "==> [1/3] Building FrameGuard v0.1.0 (beta) release app..."
cargo build --release --bin frameguard
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

New-Item -ItemType Directory -Force -Path "$root\dist" | Out-Null
Get-Process -Name "frameguard" -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 300
Copy-Item "$root\target\release\frameguard.exe" "$root\dist\frameguard.exe" -Force

Write-Host "==> [2/3] Building FrameGuard-Setup-0.1.0-beta.exe (embedding app binary)..."
cargo build --release --features installer --bin frameguard-setup
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$setupOut = "$root\dist\FrameGuard-Setup-0.1.0-beta.exe"
Copy-Item "$root\target\release\frameguard-setup.exe" $setupOut -Force

Write-Host "==> [3/3] Build complete!"
Get-Item "$root\dist\frameguard.exe", $setupOut | ForEach-Object {
    $vi = $_.VersionInfo
    Write-Host ("  {0,-34} | {1,7:N0} KB | ProductVersion: {2} | Description: {3}" -f $_.Name, ($_.Length / 1KB), $vi.ProductVersion, $vi.FileDescription)
}
