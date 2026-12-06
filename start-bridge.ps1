$ErrorActionPreference = "Stop"
Set-Location "D:\mcp-web-bridge"
New-Item -ItemType Directory -Force -Path "D:\mcp-web-bridge\data" | Out-Null

if (netstat -ano | Select-String "127\.0\.0\.1:3006\s+.*LISTENING") {
    exit 0
}

$proc = Start-Process -FilePath "D:\mcp-web-bridge\mcp-web-bridge.exe" `
    -ArgumentList @("serve", "--config", "D:\mcp-web-bridge\data\servers.json") `
    -WorkingDirectory "D:\mcp-web-bridge" `
    -WindowStyle Hidden `
    -RedirectStandardOutput "D:\mcp-web-bridge\data\bridge.out.log" `
    -RedirectStandardError "D:\mcp-web-bridge\data\bridge.err.log" `
    -PassThru

$proc.WaitForExit()
exit $proc.ExitCode
