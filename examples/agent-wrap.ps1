# Generic CLI Agent PowerShell Wrapper (L2, Windows)
# Usage: .\examples\agent-wrap.ps1 -Agent pi -Id pi-api -Command { pi "refactor auth" }

param(
  [Parameter(Mandatory = $true)][string]$Agent,
  [Parameter(Mandatory = $true)][string]$Id,
  [Parameter(Mandatory = $true)][scriptblock]$Command
)

$ctl = Join-Path $PSScriptRoot "..\cli\floatnote-ctl.mjs"
$preview = ($Command.ToString().Trim() -replace "[\r\n]+", " ")
if ($preview.Length -gt 80) { $preview = $preview.Substring(0, 80) }

node $ctl set --id $Id --agent $Agent --state running --msg "运行中: $preview"

$exitCode = 0
try {
  & $Command
  if ($LASTEXITCODE -ne $null) { $exitCode = $LASTEXITCODE }
} catch {
  $exitCode = 1
  Write-Error $_
}

if ($exitCode -eq 0) {
  node $ctl set --id $Id --agent $Agent --state done --msg "已完成: $preview"
} else {
  node $ctl set --id $Id --agent $Agent --state error --msg "异常退出 ($exitCode): $preview"
}

exit $exitCode
