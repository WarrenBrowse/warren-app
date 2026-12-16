# The decisions of the SimplySign login (ci/codemagic/simplysign-login.ps1),
# kept free of side effects so ci/test-simplysign-session.sh can run them.
# Dot-source the file.
#
# SimplySign Desktop 9.4.4.92 (decompiled): a refused /autologin closes the
# app, an accepted one keeps it running and registers every certificate of the
# account's cards in Cert:\CurrentUser\My.

# open: the wanted certificate is usable. wrong-certificate: Certum opened a
# certificate under another thumbprint, so SIMPLYSIGN_CERT_SHA1 is wrong and no
# further code helps. refused: the app closed without a certificate. waiting:
# the app runs and nothing came yet.
function Get-SimplySignVerdict {
    param(
        [Parameter(Mandatory)][string]$Thumbprint,
        [Parameter(Mandatory)][bool]$AppExited,
        [object[]]$Store = @()
    )
    $wanted = ($Thumbprint -replace '[\s:]', '').ToUpperInvariant()
    $entries = @($Store | Where-Object { $_ })
    if (@($entries | Where-Object { $_.Thumbprint.ToUpperInvariant() -eq $wanted -and $_.HasPrivateKey }).Count -gt 0) {
        return 'open'
    }
    if (@($entries | Where-Object { $_.Issuer -match 'Certum' -and $_.Thumbprint.ToUpperInvariant() -ne $wanted }).Count -gt 0) {
        return 'wrong-certificate'
    }
    if ($AppExited) {
        return 'refused'
    }
    return 'waiting'
}

# SimplySign's own log lines about the login, the cards and the certificates,
# with the login, numbers, fingerprints and tokens blanked: the workflow logs
# of this public repository are public.
function Format-SimplySignLog {
    param([Parameter(ValueFromPipeline)][AllowEmptyString()][string]$Line)
    process {
        if ($Line -notmatch '(?i)param:|logging|login|listCards|listPubKeys|listCertificates|status:|error|fail|refus|invalid|clos|SimplySign(CSP|KSP|PKCS)') {
            return
        }
        $text = $Line -replace '[^\s"''<>()]+(@|%40)[^\s"''<>()]+', '<login>' `
            -replace '[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]+', '<token>' `
            -replace '(?i)\b[0-9a-f]{12,}\b', '<hex>' `
            -replace '[A-Za-z0-9+/=_-]{24,}', '<blob>' `
            -replace '\b\d{5,}\b', '<n>'
        if ($text.Length -gt 240) {
            $text = $text.Substring(0, 240) + ' ...'
        }
        $text
    }
}
