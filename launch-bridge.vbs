Set sh = CreateObject("WScript.Shell")
sh.Run "powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File ""D:\mcp-web-bridge\start-bridge.ps1""", 0, False
