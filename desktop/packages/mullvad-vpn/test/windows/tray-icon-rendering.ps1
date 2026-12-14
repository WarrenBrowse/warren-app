# Loads every Windows tray icon the way Electron does (LoadImage at the small
# icon size of each display scale, 100 to 500 %), fails when Windows would
# stretch one or hand back other pixels than the drawing, then steps the display
# through every scale the machine offers and fails unless the real taskbar
# shows each icon pixel for pixel, its soft edges laid over the taskbar: icons
# put there by this process, and, given -Electron, by a real Electron picking
# its images the way the app does.
# Renders and photographs of the taskbar are left in -Out.
param(
    [Parameter(Mandatory = $true)][string]$Icons,
    [Parameter(Mandatory = $true)][string]$Out,
    [string]$Electron,
    [string]$SizeModule,
    [string]$ScaleModule
)

$ErrorActionPreference = 'Stop'
Add-Type -Path (Join-Path $PSScriptRoot 'TrayIconRendering.cs') `
    -ReferencedAssemblies System.Drawing, System.Windows.Forms
[TrayIconRendering]::MakeDpiAware()
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$Icons = (Resolve-Path $Icons).Path
Write-Host ([TrayIconRendering]::Environment())

$failures = New-Object System.Collections.Generic.List[string]
$checked = 0
foreach ($tree in @('.', 'beta')) {
    $dir = Join-Path $Icons $tree
    foreach ($icon in Get-ChildItem -Path $dir -Filter '*.ico' -File) {
        for ($size = [TrayIconRendering]::MinSize; $size -le [TrayIconRendering]::MaxSize; $size++) {
            $problem = [TrayIconRendering]::Check($icon.FullName, $size)
            $checked++
            if ($problem) {
                $failures.Add("$tree/$($icon.Name): $problem")
            }
        }
    }
}
Write-Host "$checked icon sizes loaded through LoadImage, $($failures.Count) with a problem"

$scales = @(100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500)
$columns = @('tray-1', 'tray-3', 'tray-6', 'tray-10', 'tray-14', 'tray-1_notification',
    'tray-6_notification', 'tray-14_notification', 'tray-1_white', 'tray-14_white',
    'tray-1_black', 'tray-14_black')
$labels = @('unsecured', 'rising', 'securing', 'rising', 'secured', 'unsec.+dot', 'secur.+dot',
    'secured+dot', 'white', 'white full', 'black', 'black full')
foreach ($tree in @('prod', 'beta')) {
    $dir = if ($tree -eq 'prod') { $Icons } else { Join-Path $Icons 'beta' }
    $paths = $columns | ForEach-Object { Join-Path $dir "$_.ico" }
    [TrayIconRendering]::RenderSheet($paths, $labels, $scales,
        [System.Drawing.ColorTranslator]::FromHtml('#F3F3F3'),
        [System.Drawing.ColorTranslator]::FromHtml('#1A1A1A'),
        (Join-Path $Out "windows-$tree-light-taskbar.png"), 4)
    [TrayIconRendering]::RenderSheet($paths, $labels, $scales,
        [System.Drawing.ColorTranslator]::FromHtml('#202020'),
        [System.Drawing.ColorTranslator]::FromHtml('#F0F0F0'),
        (Join-Path $Out "windows-$tree-dark-taskbar.png"), 4)
}

$inTray = @('tray-1', 'tray-6', 'tray-14', 'tray-14_notification') |
    ForEach-Object { Join-Path $Icons "$_.ico" }
$inTray += Join-Path (Join-Path $Icons 'beta') 'tray-14.ico'

try {
    $note = [TrayIconRendering]::ShowInTray($inTray, (Join-Path $Out 'windows-real-taskbar.png'), 4)
    Write-Host "Real taskbar: $note"
}
catch {
    Write-Host "Real taskbar screenshot unavailable on this machine: $($_.Exception.Message)"
}

function Add-TaskbarResult($label, $result) {
    Write-Host "${label}: $($result.Log)"
    foreach ($failure in $result.Failures) {
        $failures.Add($failure)
    }
}

Add-TaskbarResult 'Real taskbar at every scale, icons loaded with LoadImage' `
    ([TrayIconRendering]::TaskbarAtEveryScale($inTray, $Out, 'windows-real-taskbar-at'))

if ($Electron) {
    $shownFile = Join-Path $Out 'electron-shown-size.txt'
    $env:TRAY_ICON_SIZE_MODULE = (Resolve-Path $SizeModule).Path
    $env:TRAY_SCALE_MODULE = (Resolve-Path $ScaleModule).Path
    $env:TRAY_ICONS = $inTray -join ';'
    $env:TRAY_SHOWN_FILE = $shownFile
    $app = Start-Process -FilePath $Electron -ArgumentList "`"$(Join-Path $PSScriptRoot 'tray-electron.cjs')`"" -PassThru
    try {
        $deadline = (Get-Date).AddSeconds(60)
        while (-not (Test-Path $shownFile) -and (Get-Date) -lt $deadline) {
            Start-Sleep -Seconds 1
        }
        if (-not (Test-Path $shownFile)) {
            throw 'Electron put no icon in the tray within a minute'
        }
        Write-Host "Electron tray entries promoted: $([TrayIconRendering]::Promote())"
        Add-TaskbarResult 'Real taskbar at every scale, icons picked by Electron' `
            ([TrayIconRendering]::ElectronTaskbarAtEveryScale($inTray, $Out, 'windows-electron-taskbar-at', $shownFile))
    }
    finally {
        Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue
    }
}

if ($failures.Count -gt 0) {
    $failures | Select-Object -First 40 | ForEach-Object { Write-Host "::error::$_" }
    throw "$($failures.Count) icon sizes would not reach the tray exactly as drawn"
}
