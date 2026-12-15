# Resolve a working CLI without changing PATH for the rest of the build.
$ErrorActionPreference = 'Stop'
$git = Get-Command git.exe -CommandType Application -ErrorAction SilentlyContinue
$candidates = @(
    (Get-Command openssl.exe -CommandType Application -ErrorAction SilentlyContinue).Source
    "$env:ProgramFiles\OpenSSL\bin\openssl.exe"
    "$env:ProgramFiles\OpenSSL-Win64\bin\openssl.exe"
    if ($git) {
        $gitRoot = Split-Path (Split-Path $git.Source)
        "$gitRoot\mingw64\bin\openssl.exe"
        "$gitRoot\usr\bin\openssl.exe"
    }
)
foreach ($candidate in $candidates) {
    if (!$candidate -or !(Test-Path -LiteralPath $candidate -PathType Leaf)) { continue }
    & $candidate version
    if ($LASTEXITCODE -eq 0) {
        Write-Host "Using OpenSSL: $candidate"
        "AIPROXY_TEST_OPENSSL=$candidate" | Out-File -FilePath $env:GITHUB_ENV -Encoding utf8 -Append
        exit 0
    }
}
throw 'OpenSSL CLI not found or not working. Install OpenSSL or Git for Windows before the capture smoke test.'
