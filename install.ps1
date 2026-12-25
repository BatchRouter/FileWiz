# Installs FileWiz for this account on Windows.
#   irm https://github.com/BatchRouter/FileWiz/releases/download/v0.2.0/install.ps1 | iex
# A specific version: set $env:FILEWIZ_VERSION to a tag such as v0.2.0 first.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    $version = $env:FILEWIZ_VERSION
    if ($version -and $version -notmatch '\Av[0-9]+\.[0-9]+\.[0-9]+\z') { throw 'Write the version like v0.2.0.' }
    $processor = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    $file = switch ($processor) {
        'AMD64' { 'filewiz-windows-x64-setup.exe' }
        'ARM64' { 'filewiz-windows-arm64-setup.exe' }
        default { throw 'FileWiz needs a 64-bit Windows.' }
    }
    $base = 'https://github.com/BatchRouter/FileWiz/releases/download'
    $protocols = [Net.ServicePointManager]::SecurityProtocol
    $folder = [IO.Directory]::CreateDirectory((Join-Path ([IO.Path]::GetTempPath()) "filewiz-$([Guid]::NewGuid())"))
    try {
        # An older PowerShell does not offer TLS 1.2 by itself.
        [Net.ServicePointManager]::SecurityProtocol = $protocols -bor [Net.SecurityProtocolType]::Tls12
        # GitHub never calls a preview the latest release, so ask for the newest one.
        if (-not $version) {
            $version = (Invoke-RestMethod -UseBasicParsing -Uri 'https://api.github.com/repos/BatchRouter/FileWiz/releases?per_page=1')[0].tag_name
        }
        $source = "$base/$version"
        $setup = Join-Path $folder.FullName $file
        $list = Join-Path $folder.FullName 'SHA256SUMS'
        Invoke-WebRequest -UseBasicParsing -Uri "$source/SHA256SUMS" -OutFile $list
        Invoke-WebRequest -UseBasicParsing -Uri "$source/$file" -OutFile $setup
        $expected = foreach ($line in [IO.File]::ReadAllLines($list)) {
            $sum, $name = $line -split '\s+', 2
            if ($name -ceq $file) { $sum }
        }
        if (-not $expected -or (Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash -ne $expected) {
            throw 'The download is damaged. Nothing was installed.'
        }
        $process = Start-Process -FilePath $setup -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -Wait -PassThru
        if ($process.ExitCode -ne 0) { throw "The setup ended with status $($process.ExitCode)." }
        Write-Host 'FileWiz is installed. You find it in the Start menu.'
    } finally {
        [Net.ServicePointManager]::SecurityProtocol = $protocols
        $folder.Delete($true)
    }
}
