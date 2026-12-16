# The one-time code of a Certum SimplySign account: RFC 6238 with HMAC-SHA256,
# 6 digits, a 30 s step, keyed by the Base32 seed of the account's activation
# QR code. Dot-source the file and call Get-SimplySignTotp.
#
# The seed opens the signing certificate as surely as the certificate's key
# would: no error message names it, and the key bytes are cleared once used.

function ConvertFrom-SimplySignBase32 {
    param([Parameter(Mandatory)][AllowEmptyString()][string]$Text)
    $alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'
    $clean = ($Text -replace '[\s-]', '').ToUpperInvariant().TrimEnd('=')
    if ($clean.Length -eq 0) {
        throw 'the SimplySign seed is empty'
    }
    $bytes = New-Object System.Collections.Generic.List[byte]
    $buffer = 0
    $bits = 0
    foreach ($char in $clean.ToCharArray()) {
        $index = $alphabet.IndexOf($char)
        if ($index -lt 0) {
            throw 'the SimplySign seed is not Base32'
        }
        $buffer = (($buffer -shl 5) -bor $index) -band 0xFFFF
        $bits += 5
        if ($bits -ge 8) {
            $bits -= 8
            $bytes.Add([byte](($buffer -shr $bits) -band 0xFF))
        }
    }
    return , $bytes.ToArray()
}

function Get-SimplySignTotp {
    param(
        [Parameter(Mandatory)][AllowEmptyString()][string]$Secret,
        [long]$UnixTime = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    )
    $key = ConvertFrom-SimplySignBase32 -Text $Secret
    $counter = [BitConverter]::GetBytes([long][Math]::Floor($UnixTime / 30))
    if ([BitConverter]::IsLittleEndian) {
        [Array]::Reverse($counter)
    }
    $hmac = [System.Security.Cryptography.HMACSHA256]::new($key)
    try {
        $digest = $hmac.ComputeHash($counter)
    } finally {
        $hmac.Dispose()
        [Array]::Clear($key, 0, $key.Length)
    }
    $offset = $digest[$digest.Length - 1] -band 0x0F
    $binary = (([int]($digest[$offset] -band 0x7F)) -shl 24) -bor `
        (([int]$digest[$offset + 1]) -shl 16) -bor `
        (([int]$digest[$offset + 2]) -shl 8) -bor `
        ([int]$digest[$offset + 3])
    return ($binary % 1000000).ToString('D6')
}

# Seconds to wait before a code may be sent: Certum refuses a second code from
# a step whose code it refused, checks a code some seconds after receiving it,
# and locks an account after repeated refusals. So a code comes from a step
# after LastStep with at least 20 s of it left; 0 means now.
function Get-SimplySignWait {
    param(
        [long]$UnixTime = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds(),
        [long]$LastStep = -1
    )
    $step = [long][Math]::Floor($UnixTime / 30)
    $left = 30 - ($UnixTime % 30)
    if ($step -gt $LastStep -and $left -ge 20) {
        return 0
    }
    return $left
}
