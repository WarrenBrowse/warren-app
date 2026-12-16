# Opens the Certum code signing certificate on a Windows release runner.
#
# The certificate's key never leaves Certum's cloud. SimplySign Desktop, once
# signed in, presents it as a virtual smart card, and the certificate then sits
# in Cert:\CurrentUser\My, where signtool finds it by thumbprint (build.sh).
#
# The login is the app's own unattended switch, /autologin <account> <code>
# (read from SimplySign Desktop 9.4.4.92's entry point; Certum's manuals only
# document the tray menu). A refused code closes the app; an accepted one keeps
# it running and registers the account's certificates. A second code is sent
# only after a refusal, from a 30 s step no earlier attempt used: Certum
# refuses a step twice and locks an account after repeated refusals, and a
# second /autologin would close an accepted session.
#
# Environment: SIMPLYSIGN_USER, SIMPLYSIGN_TOTP_SECRET, SIMPLYSIGN_CERT_SHA1.
#
#   pwsh -NoProfile -File ci/codemagic/simplysign-login.ps1
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'simplysign-totp.ps1')
. (Join-Path $PSScriptRoot 'simplysign-install.ps1')
. (Join-Path $PSScriptRoot 'simplysign-session.ps1')

foreach ($name in 'SIMPLYSIGN_USER', 'SIMPLYSIGN_TOTP_SECRET', 'SIMPLYSIGN_CERT_SHA1') {
    if ([string]::IsNullOrWhiteSpace([Environment]::GetEnvironmentVariable($name))) {
        throw "$name is not set"
    }
}
$thumbprint = ($env:SIMPLYSIGN_CERT_SHA1 -replace '[\s:]', '').ToUpperInvariant()
$app = Install-SimplySignDesktop

function Get-Store {
    @(Get-ChildItem Cert:\CurrentUser\My | Select-Object Thumbprint, Issuer, HasPrivateKey)
}

function Show-SimplySignLog {
    $dir = Join-Path ([Environment]::GetFolderPath('MyDocuments')) 'SimplySignLog'
    $log = Get-ChildItem -LiteralPath $dir -Filter '*log.txt' -File -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (-not $log) {
        Write-Host "SimplySign wrote no log in $dir"
        return
    }
    Write-Host "--- SimplySign log $($log.Name), redacted"
    Get-Content -LiteralPath $log.FullName -Tail 300 | Format-SimplySignLog |
        Select-Object -Last 40 | ForEach-Object { Write-Host $_ }
}

$lastStep = -1L
function Get-FreshCode {
    while ($true) {
        $wait = Get-SimplySignWait -UnixTime ([DateTimeOffset]::UtcNow.ToUnixTimeSeconds()) -LastStep $lastStep
        if ($wait -eq 0) {
            break
        }
        Start-Sleep -Seconds $wait
    }
    $now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $script:lastStep = [long][Math]::Floor($now / 30)
    $code = Get-SimplySignTotp -Secret $env:SIMPLYSIGN_TOTP_SECRET -UnixTime $now
    Write-Host "::add-mask::$code"
    return $code
}

$verdict = Get-SimplySignVerdict -Thumbprint $thumbprint -AppExited $false -Store (Get-Store)
for ($attempt = 1; $attempt -le 2 -and $verdict -in 'waiting', 'refused'; $attempt++) {
    $code = Get-FreshCode
    Write-Host "SimplySign /autologin, attempt $attempt"
    $process = Start-Process -FilePath $app -ArgumentList @('/autologin', $env:SIMPLYSIGN_USER, $code) -PassThru
    $code = $null
    $deadline = (Get-Date).AddSeconds(90)
    do {
        Start-Sleep -Seconds 2
        $verdict = Get-SimplySignVerdict -Thumbprint $thumbprint -AppExited $process.HasExited -Store (Get-Store)
    } while ($verdict -eq 'waiting' -and (Get-Date) -lt $deadline)
    Write-Host "SimplySign attempt $attempt`: $verdict"
    if ($verdict -ne 'refused') {
        break
    }
}

switch ($verdict) {
    'open' {
        $certificate = Get-ChildItem Cert:\CurrentUser\My | Where-Object { $_.Thumbprint -eq $thumbprint } | Select-Object -First 1
        Write-Host "SimplySign certificate open: $($certificate.Subject), until $($certificate.NotAfter.ToString('yyyy-MM-dd'))"
    }
    'wrong-certificate' {
        $opened = (Get-Store | Where-Object { $_.Issuer -match 'Certum' } | ForEach-Object Thumbprint) -join ', '
        throw "SimplySign opened the Certum certificate $opened, but SIMPLYSIGN_CERT_SHA1 names $thumbprint`: set the secret to the SHA-1 of the certificate's DER bytes"
    }
    'refused' {
        Show-SimplySignLog
        throw 'Certum refused the one-time code on every attempt: check SIMPLYSIGN_USER and SIMPLYSIGN_TOTP_SECRET before another run, repeated refusals lock the account'
    }
    default {
        Show-SimplySignLog
        throw 'SimplySign accepted the login but no certificate reached Cert:\CurrentUser\My within 90 s'
    }
}
