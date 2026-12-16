# Shows what SimplySign Desktop does on a Windows runner without signing in:
# the switches its binary knows, the settings it writes, and the windows and
# screen after each launch, saved as PNG files for the workflow artifact. It
# never reads the one-time code seed and never sends a code, so it can run as
# often as needed without counting toward locking the account.
#
# Certum documents the tray menu and the login window, not the command line
# (SimplySign Desktop user documentation, files.certum.eu), so the probe reads
# the binary itself.
#
#   pwsh -NoProfile -File ci/codemagic/simplysign-probe.ps1 <screenshot dir>
param([Parameter(Mandatory)][string]$OutDir)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'simplysign-install.ps1')
$app = Install-SimplySignDesktop

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -Namespace WarrenProbe -Name Win -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc f, System.IntPtr p);
[DllImport("user32.dll")] public static extern int GetWindowText(System.IntPtr h, System.Text.StringBuilder s, int n);
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(System.IntPtr h, out uint pid);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(System.IntPtr h);
public delegate bool EnumProc(System.IntPtr h, System.IntPtr p);
'@

function Save-Screen([string]$Name) {
    $bounds = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $bitmap = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    try {
        $graphics.CopyFromScreen($bounds.Left, $bounds.Top, 0, 0, $bitmap.Size)
        $bitmap.Save((Join-Path $OutDir "$Name.png"), [System.Drawing.Imaging.ImageFormat]::Png)
    } catch {
        Write-Host "no screenshot for $Name`: $($_.Exception.Message)"
    } finally {
        $graphics.Dispose()
        $bitmap.Dispose()
    }
}

function Show-Windows([string]$When) {
    $lines = [System.Collections.Generic.List[string]]::new()
    [WarrenProbe.Win+EnumProc]$visit = {
        param($handle, $unused)
        if ([WarrenProbe.Win]::IsWindowVisible($handle)) {
            $title = [Text.StringBuilder]::new(256)
            [void][WarrenProbe.Win]::GetWindowText($handle, $title, 256)
            if ($title.Length -gt 0) {
                [uint32]$owner = 0
                [void][WarrenProbe.Win]::GetWindowThreadProcessId($handle, [ref]$owner)
                $name = (Get-Process -Id $owner -ErrorAction SilentlyContinue).ProcessName
                $lines.Add("  $name ($owner): '$title'")
            }
        }
        $true
    }
    [void][WarrenProbe.Win]::EnumWindows($visit, [IntPtr]::Zero)
    $processes = @(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -match 'SimplySign|Certum' } |
        ForEach-Object { "$($_.ProcessName) ($($_.Id)), session $($_.SessionId)" })
    Write-Host "== $When"
    Write-Host "SimplySign processes: $($processes -join '; ')"
    Write-Host "visible titled windows:"
    $lines | ForEach-Object { Write-Host $_ }
    Save-Screen ($When -replace '[^A-Za-z0-9]+', '-')
}

Write-Host "runner session: $((Get-Process -Id $PID).SessionId), interactive: $([Environment]::UserInteractive)"
foreach ($service in 'SCardSvr', 'CertPropSvc', 'ScDeviceEnum') {
    $s = Get-Service -Name $service -ErrorAction SilentlyContinue
    Write-Host "service $service`: $(if ($s) { "$($s.Status), start $($s.StartType)" } else { 'absent' })"
}

# The switches the binary itself names: ASCII and UTF-16 strings that start
# with a slash and a letter.
$bytes = [IO.File]::ReadAllBytes($app)
$ascii = [Text.Encoding]::ASCII.GetString($bytes)
$wide = [Text.Encoding]::Unicode.GetString($bytes)
$switches = @([regex]::Matches($ascii + "`n" + $wide, '(?<![A-Za-z0-9/])/[a-z][a-z_]{3,24}(?![A-Za-z0-9/.])') |
    ForEach-Object Value | Sort-Object -Unique)
Write-Host "switch-like strings in $([IO.Path]::GetFileName($app)): $($switches -join ' ')"
$settings = @([regex]::Matches($ascii + "`n" + $wide, '(ShowLoginDialog\w*|Unregister\w*|Remember\w*|Forget\w*|Autostart\w*|LangID)') |
    ForEach-Object Value | Sort-Object -Unique)
Write-Host "setting-like names: $($settings -join ' ')"

Show-Windows 'before launch'
Start-Process -FilePath $app
Start-Sleep -Seconds 15
Show-Windows 'after first launch'
$key = 'HKCU:\Software\Certum\SimplySign'
if (Test-Path $key) {
    Write-Host "settings written by the first launch:"
    (Get-ItemProperty $key).PSObject.Properties | Where-Object { $_.Name -notlike 'PS*' } |
        ForEach-Object { Write-Host "  $($_.Name) = $($_.Value)" }
} else {
    Write-Host "no $key after the first launch"
}
Start-Process -FilePath $app
Start-Sleep -Seconds 15
Show-Windows 'after second launch'
Get-Process SimplySignDesktop -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Seconds 3
if (Test-Path $key) {
    New-ItemProperty -Path $key -Name ShowLoginDialogOnStart -Value 1 -PropertyType DWord -Force | Out-Null
}
Start-Process -FilePath $app
Start-Sleep -Seconds 15
Show-Windows 'after a launch with ShowLoginDialogOnStart'
Get-Process SimplySignDesktop -ErrorAction SilentlyContinue | Stop-Process -Force
