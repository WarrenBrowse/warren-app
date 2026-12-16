# Installs SimplySign Desktop on a Windows runner and returns the path of its
# executable. Dot-source the file and call Install-SimplySignDesktop.
function Install-SimplySignDesktop {
    $version = '9.4.4.92'
    $msiUrl = "https://files.certum.eu/software/SimplySignDesktop/Windows/$version/SimplySignDesktop-$version-64-bit-en.msi"
    $app = 'C:\Program Files\Certum\SimplySign Desktop\SimplySignDesktop.exe'
    if (-not (Test-Path $app)) {
        $msi = Join-Path $env:RUNNER_TEMP "SimplySignDesktop-$version.msi"
        Invoke-WebRequest -Uri $msiUrl -OutFile $msi -UseBasicParsing
        # The installer runs as an administrator on the machine that then signs
        # a release: it must carry Certum's own valid signature.
        $signature = Get-AuthenticodeSignature -FilePath $msi
        if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'Asseco|Certum') {
            throw "SimplySign Desktop $version is not signed by Certum (status $($signature.Status), signer $($signature.SignerCertificate.Subject))"
        }
        $install = Start-Process msiexec.exe -ArgumentList "/i `"$msi`" /qn /norestart" -Wait -PassThru
        if ($install.ExitCode -notin 0, 3010) {
            throw "msiexec failed with exit code $($install.ExitCode)"
        }
    }
    return $app
}
