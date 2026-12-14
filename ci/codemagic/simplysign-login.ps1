# Opens the Certum code signing certificate on a Windows release runner.
#
# The certificate's key never leaves Certum's cloud. SimplySign Desktop, once
# signed in, presents it as a virtual smart card, and the certificate then sits
# in Cert:\CurrentUser\My, where signtool finds it by thumbprint (build.sh,
# WARREN_WIN_SIGN_BACKEND=thumbprint). SimplySign has no command-line sign-in,
# so this script types the account name and the one-time code of its TOTP seed
# into the desktop app's login window.
#
# Environment: SIMPLYSIGN_USER, SIMPLYSIGN_TOTP_SECRET, SIMPLYSIGN_CERT_SHA1.
#
#   pwsh -NoProfile -File ci/codemagic/simplysign-login.ps1
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'simplysign-totp.ps1')

$version = '9.4.4.92'
$msiUrl = "https://files.certum.eu/software/SimplySignDesktop/Windows/$version/SimplySignDesktop-$version-64-bit-en.msi"
$app = 'C:\Program Files\Certum\SimplySign Desktop\SimplySignDesktop.exe'

foreach ($name in 'SIMPLYSIGN_USER', 'SIMPLYSIGN_TOTP_SECRET', 'SIMPLYSIGN_CERT_SHA1') {
    if ([string]::IsNullOrWhiteSpace([Environment]::GetEnvironmentVariable($name))) {
        throw "$name is not set"
    }
}
$thumbprint = ($env:SIMPLYSIGN_CERT_SHA1 -replace '[\s:]', '').ToUpperInvariant()

if (-not (Test-Path $app)) {
    $msi = Join-Path $env:RUNNER_TEMP "SimplySignDesktop-$version.msi"
    Invoke-WebRequest -Uri $msiUrl -OutFile $msi -UseBasicParsing
    # The installer runs as an administrator on the machine that then signs a
    # release: it must carry Certum's own valid signature.
    $signature = Get-AuthenticodeSignature -FilePath $msi
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'Asseco|Certum') {
        throw "SimplySign Desktop $version is not signed by Certum (status $($signature.Status), signer $($signature.SignerCertificate.Subject))"
    }
    $install = Start-Process msiexec.exe -ArgumentList "/i `"$msi`" /qn /norestart" -Wait -PassThru
    if ($install.ExitCode -notin 0, 3010) {
        throw "msiexec failed with exit code $($install.ExitCode)"
    }
}

function Find-Certificate {
    Get-ChildItem Cert:\CurrentUser\My |
        Where-Object { $_.Thumbprint -eq $thumbprint -and $_.HasPrivateKey } |
        Select-Object -First 1
}

function Find-LoginWindow {
    Get-Process |
        Where-Object { $_.MainWindowHandle -ne 0 -and $_.MainWindowTitle -like '*SimplySign*' } |
        Select-Object -First 1
}

$shell = New-Object -ComObject WScript.Shell
function Send-Text([string]$Text) {
    $shell.SendKeys(($Text -replace '([+^%~(){}\[\]])', '{$1}'))
}

for ($attempt = 1; $attempt -le 3 -and -not (Find-Certificate); $attempt++) {
    Start-Process -FilePath $app
    $window = $null
    for ($i = 0; $i -lt 30 -and -not $window; $i++) {
        Start-Sleep -Seconds 1
        $window = Find-LoginWindow
    }
    if (-not $window) {
        Write-Host "::warning::SimplySign Desktop showed no login window (attempt $attempt)"
        continue
    }

    # A code typed in the last seconds of its step can expire on the way.
    $left = 30 - ([DateTimeOffset]::UtcNow.ToUnixTimeSeconds() % 30)
    if ($left -lt 10) {
        Start-Sleep -Seconds ($left + 1)
    }
    $code = Get-SimplySignTotp -Secret $env:SIMPLYSIGN_TOTP_SECRET
    Write-Host "::add-mask::$code"

    [void]$shell.AppActivate($window.Id)
    Start-Sleep -Milliseconds 500
    $shell.SendKeys('^a')
    Send-Text $env:SIMPLYSIGN_USER
    $shell.SendKeys('{TAB}')
    $shell.SendKeys('^a')
    Send-Text $code
    $shell.SendKeys('{ENTER}')
    $code = $null

    for ($i = 0; $i -lt 60 -and -not (Find-Certificate); $i++) {
        Start-Sleep -Seconds 2
    }
}

$certificate = Find-Certificate
if (-not $certificate) {
    $present = (Get-ChildItem Cert:\CurrentUser\My | ForEach-Object { $_.Thumbprint }) -join ', '
    throw "the SimplySign certificate $thumbprint did not reach Cert:\CurrentUser\My (present: $present)"
}
Write-Host "SimplySign certificate open: $($certificate.Subject), until $($certificate.NotAfter.ToString('yyyy-MM-dd'))"
