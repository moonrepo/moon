#!/usr/bin/env pwsh
# Copyright 2026 Titon Tech, LLC

# Thanks to Deno for the original script:
# https://github.com/denoland/deno_install/blob/master/install.ps1

$ErrorActionPreference = 'Stop'

$Target = "proto_cli-x86_64-pc-windows-msvc"

# Determine version and arguments

$Version = "latest"

$SetupArgs = New-Object -TypeName "System.Collections.ArrayList"
$SetupArgs.Add("setup") | Out-Null

ForEach ($Arg in $Args){
  if ($Arg.StartsWith("-")) {
    $SetupArgs.Add($Arg) | Out-Null
  } else {
    $Version = $Arg;
  }
}

$DownloadUrl = if ($Version -eq "latest") {
  "https://github.com/moonrepo/proto/releases/latest/download/${Target}.zip"
} else {
  "https://github.com/moonrepo/proto/releases/download/v${Version}/${Target}.zip"
}

$HomeDir = if ($env:PROTO_HOME) {
  $env:PROTO_HOME
} elseif ($env:XDG_DATA_HOME) {
  "$($env:XDG_DATA_HOME)\proto"
} else {
  "${Home}\.proto"
}

$TempDir = "${HomeDir}\temp\proto\${Target}"
$DownloadFile = "${TempDir}.zip"
$InstallDir =  "${HomeDir}\bin"
$BinPath = "${InstallDir}\proto.exe"
$ShimPath = "${InstallDir}\proto-shim.exe"

# Download and unpack in temp dir

if (!(Test-Path $TempDir)) {
  New-Item $TempDir -ItemType Directory | Out-Null
}

$wc = New-Object Net.Webclient
$GitHubToken = if ($env:PROTO_GITHUB_TOKEN) { $env:PROTO_GITHUB_TOKEN } else { $env:GITHUB_TOKEN }

# Release URLs on github.com ignore tokens, so when a token is available,
# download the asset through the API to avoid unauthenticated rate limits.
if ($GitHubToken) {
  $ReleaseUrl = if ($Version -eq "latest") {
    "https://api.github.com/repos/moonrepo/proto/releases/latest"
  } else {
    "https://api.github.com/repos/moonrepo/proto/releases/tags/v${Version}"
  }

  try {
    $Release = Invoke-RestMethod -Uri $ReleaseUrl -UseBasicParsing -Headers @{
      Authorization = "Bearer $GitHubToken"
      Accept = "application/vnd.github+json"
    }
    $Asset = $Release.assets | Where-Object { $_.name -eq "${Target}.zip" } | Select-Object -First 1

    # Resolve the redirect manually to keep the GitHub token from being sent
    # to the signed storage URL on another host.
    $Request = [Net.HttpWebRequest]::Create($Asset.url)
    $Request.AllowAutoRedirect = $false
    $Request.Accept = "application/octet-stream"
    $Request.UserAgent = "proto-installer"
    $Request.Headers.Add("Authorization", "Bearer $GitHubToken")
    $Response = $Request.GetResponse()
    $AssetUrl = $Response.Headers["Location"]
    $Response.Close()
  } catch {
    $AssetUrl = $null
  }

  if ($AssetUrl) {
    $DownloadUrl = $AssetUrl
  } else {
    Write-Output "Unable to resolve the proto release through the GitHub API, downloading without authentication"
  }
}

$wc.downloadFile($DownloadUrl, $DownloadFile)

if ($env:PROTO_DEBUG -eq "true") {
  Expand-Archive -Path $DownloadFile -DestinationPath $TempDir -PassThru
} else {
  Expand-Archive -Path $DownloadFile -DestinationPath $TempDir
}

# Move to bin dir and clean up

if (!(Test-Path $InstallDir)) {
  New-Item $InstallDir -ItemType Directory | Out-Null
}

Copy-Item "${TempDir}\proto.exe" -Destination $BinPath -Force

if (Test-Path "${TempDir}\proto-shim.exe") {
  Copy-Item "${TempDir}\proto-shim.exe" -Destination $ShimPath -Force
}

Remove-Item $TempDir -Recurse -Force
Remove-Item $DownloadFile -Force

if ($env:PROTO_DEBUG -eq "true") {
  Write-Output "target=${Target}"
	Write-Output "download_url=${DownloadUrl}"
	Write-Output "bin_path=${BinPath}"
	Write-Output "shim_path=${ShimPath}"
	Write-Output ""
}

# Run setup script to update shells

if (-not $env:PROTO_LOG) {
  $env:PROTO_LOG = "error"
}

$env:STARBASE_FORCE_TTY = "true"

# We can't automatically run setup for the following reasons:
#   - Interactive prompts don't work in piped commands
#   - There's no way to pass arguments to `iex`

# Start-Process -FilePath $BinPath -ArgumentList $SetupArgs -NoNewWindow -Wait

Write-Output "Successfully installed proto! Run the command below to finish setting"
Write-Output "up your environment, by modifying PATH, and configuring your shell."
Write-Output ""
Write-Output "  $BinPath setup"
Write-Output ""
Write-Output "Pass --help to view all available options."
Write-Output "Need help? Join our Discord https://discord.gg/qCh9MEynv2"

