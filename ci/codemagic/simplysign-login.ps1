# Opens the Certum code signing certificate on a Windows release runner.
#
# The certificate's key never leaves Certum's cloud. SimplySign Desktop, once
# signed in, presents it as a virtual smart card, and the certificate then sits
# in Cert:\CurrentUser\My, where signtool finds it by thumbprint (build.sh).
#
# SimplySign Desktop starts in the tray: its first launch shows no window, so
# finding a login window by title and typing into it failed on the first prod
# dry run. The app's own unattended login (/autologin <account> <code>) comes
# first; the login dialog, forced open by its registry switch and filled
# through the clipboard, is the fallback. Every code comes from a 30 s step no
# earlier attempt used (Get-SimplySignWait): Certum refuses a step twice and
# locks an account after repeated refusals, so the attempts are few.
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

Add-Type -Namespace WarrenSign -Name Win -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc f, System.IntPtr p);
[DllImport("user32.dll")] public static extern int GetWindowText(System.IntPtr h, System.Text.StringBuilder s, int n);
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(System.IntPtr h, out uint pid);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(System.IntPtr h);
[DllImport("user32.dll")] public static extern bool ShowWindow(System.IntPtr h, int cmd);
[DllImport("user32.dll")] public static extern bool SetForegroundWindow(System.IntPtr h);
public delegate bool EnumProc(System.IntPtr h, System.IntPtr p);
'@

function Find-Certificate {
    Get-ChildItem Cert:\CurrentUser\My |
        Where-Object { $_.Thumbprint -eq $thumbprint -and $_.HasPrivateKey } |
        Select-Object -First 1
}

function Wait-Certificate([int]$Seconds) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    do {
        $found = Find-Certificate
        if ($found) {
            return $found
        }
        Start-Sleep -Seconds 2
    } while ((Get-Date) -lt $deadline)
    return $null
}

# The visible windows of SimplySign Desktop, dialogs included: a tray app's
# dialog is not its process's main window.
function Get-SimplySignWindows {
    $ids = @(Get-Process SimplySignDesktop -ErrorAction SilentlyContinue | ForEach-Object Id)
    $found = [System.Collections.Generic.List[object]]::new()
    [WarrenSign.Win+EnumProc]$visit = {
        param($handle, $unused)
        [uint32]$owner = 0
        [void][WarrenSign.Win]::GetWindowThreadProcessId($handle, [ref]$owner)
        if ($ids -contains $owner -and [WarrenSign.Win]::IsWindowVisible($handle)) {
            $title = [Text.StringBuilder]::new(256)
            [void][WarrenSign.Win]::GetWindowText($handle, $title, 256)
            $found.Add([pscustomobject]@{ Handle = $handle; Title = $title.ToString() })
        }
        $true
    }
    [void][WarrenSign.Win]::EnumWindows($visit, [IntPtr]::Zero)
    return $found.ToArray()
}

function Show-SimplySignWindows([string]$When) {
    $count = @(Get-Process SimplySignDesktop -ErrorAction SilentlyContinue).Count
    $titles = (Get-SimplySignWindows | ForEach-Object { "'$($_.Title)'" }) -join ', '
    Write-Host "SimplySign $When`: $count process(es), visible windows: $titles"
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

$certificate = Find-Certificate

for ($attempt = 1; $attempt -le 2 -and -not $certificate; $attempt++) {
    $code = Get-FreshCode
    Write-Host "SimplySign unattended login, attempt $attempt"
    Start-Process -FilePath $app -ArgumentList @('/autologin', $env:SIMPLYSIGN_USER, $code)
    $code = $null
    $certificate = Wait-Certificate 60
    if (-not $certificate) {
        Show-SimplySignWindows "after unattended login $attempt"
    }
}

if (-not $certificate) {
    Write-Host 'SimplySign falls back to its login dialog'
    Get-Process SimplySignDesktop -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep -Seconds 3
    New-Item -Path 'HKCU:\Software\Certum\SimplySign' -Force | Out-Null
    New-ItemProperty -Path 'HKCU:\Software\Certum\SimplySign' -Name ShowLoginDialogOnStart `
        -Value 1 -PropertyType DWord -Force | Out-Null
    $shell = New-Object -ComObject WScript.Shell
    $dialog = $null
    # The first launch may only start the tray daemon; a second one opens the
    # dialog.
    for ($launch = 1; $launch -le 2 -and -not $dialog; $launch++) {
        Start-Process -FilePath $app
        for ($i = 0; $i -lt 20 -and -not $dialog; $i++) {
            Start-Sleep -Seconds 1
            $dialog = Get-SimplySignWindows | Where-Object { $_.Title -match 'SimplySign|Log ?in|Sign ?in' } |
                Select-Object -First 1
        }
    }
    if ($dialog) {
        $code = Get-FreshCode
        [void][WarrenSign.Win]::ShowWindow($dialog.Handle, 9)
        # A key press lets this process move the foreground to another window.
        $shell.SendKeys('%')
        [void][WarrenSign.Win]::SetForegroundWindow($dialog.Handle)
        Start-Sleep -Milliseconds 500
        Set-Clipboard -Value $env:SIMPLYSIGN_USER
        $shell.SendKeys('^a'); $shell.SendKeys('{DEL}'); $shell.SendKeys('^v')
        Start-Sleep -Milliseconds 300
        $shell.SendKeys('{TAB}')
        Start-Sleep -Milliseconds 300
        Set-Clipboard -Value $code
        $shell.SendKeys('^a'); $shell.SendKeys('{DEL}'); $shell.SendKeys('^v')
        Start-Sleep -Milliseconds 300
        $shell.SendKeys('{ENTER}')
        Set-Clipboard -Value ' '
        $code = $null
        $certificate = Wait-Certificate 60
    }
    if (-not $certificate) {
        Show-SimplySignWindows 'after the login dialog'
    }
}

if (-not $certificate) {
    $present = (Get-ChildItem Cert:\CurrentUser\My | ForEach-Object { $_.Thumbprint }) -join ', '
    throw "the SimplySign certificate $thumbprint did not reach Cert:\CurrentUser\My (present: $present)"
}
Write-Host "SimplySign certificate open: $($certificate.Subject), until $($certificate.NotAfter.ToString('yyyy-MM-dd'))"
